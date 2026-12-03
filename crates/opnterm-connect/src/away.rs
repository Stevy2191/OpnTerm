// SPDX-License-Identifier: GPL-3.0-or-later
//! "Only when away": an SSH host set to a network that is used only when
//! away is tried directly first, and through the network when that fails.
//!
//! The rules that keep this safe on someone else's network:
//!
//! - Only with a saved host key for the address. The direct try counts only
//!   if the host's key is that saved key, so a different machine at the same
//!   address (a café's 192.168.1.10) is never used. The key check comes
//!   before sign-in, so nothing about the user is sent to the wrong machine,
//!   and a key that does not match is not shown as "Host key changed": the
//!   network is used instead.
//! - Without a saved key (a host never connected to), and for Telnet, which
//!   has no key to check, the network is used, so the first trust is made on
//!   the trusted path.
//! - The direct try gets [`HEAD_START`]. If it has no TCP connection by then
//!   (or no answer by [`DIRECT_ANSWER`]), the network starts alongside it and
//!   the first path whose key passes wins. The winner is remembered per
//!   address until the computer's network changes ([`network_changed`]), so
//!   later connections skip the race; a failure on the remembered path falls
//!   back to the race once.

use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use opnterm_core::ids::NetworkId;
use opnterm_core::network::UseNetwork;
use opnterm_core::repo::KnownHostEntry;
use opnterm_ssh::client::{Handshake, KeyCheck, Prompter, SshClient, SshConnectOptions, SshError};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::network::{Dialer, shared_manager};
use crate::{ConnectError, timed_out};

/// How long the direct try runs alone without a TCP connection.
pub const HEAD_START: Duration = Duration::from_millis(1500);
/// How long a direct try with a TCP connection may take to show its host
/// key before the network starts as well (an SSH handshake on a LAN takes
/// well under a second).
const DIRECT_ANSWER: Duration = Duration::from_secs(5);
/// The most a direct try may take.
const DIRECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the computer's network is looked at.
const NETWORK_CHECK: Duration = Duration::from_secs(3);

/// Which way a connection went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Direct,
    Network,
}

/// One endpoint reached through one network.
type PathKey = (NetworkId, String, u16);

static LAST: LazyLock<Mutex<HashMap<PathKey, Way>>> = LazyLock::new(Default::default);

fn last() -> std::sync::MutexGuard<'static, HashMap<PathKey, Way>> {
    LAST.lock().unwrap_or_else(|e| e.into_inner())
}

fn key(network: NetworkId, address: &str, port: u16) -> PathKey {
    (network, address.trim().to_lowercase(), port)
}

/// The way the last connection to `address:port` (set to `network`) went,
/// since the computer's network last changed.
pub fn last_route(network: NetworkId, address: &str, port: u16) -> Option<Way> {
    last().get(&key(network, address, port)).copied()
}

/// The computer's network changed (or it woke): the remembered ways are
/// forgotten, and running networks move to a new socket and handshake again.
pub fn network_changed() {
    last().clear();
    shared_manager().network_changed();
}

/// What says which network the computer is on: its interface addresses,
/// and the source addresses of its default routes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Where {
    addresses: Vec<IpAddr>,
    routes: [Option<IpAddr>; 2],
}

/// The local address the system would send to `to` from. A UDP "connect"
/// only picks a route: nothing is sent.
fn route_source(to: &str) -> Option<IpAddr> {
    let bind = if to.starts_with('[') {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let s = UdpSocket::bind(bind).ok()?;
    s.connect(to).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

fn where_now() -> Where {
    let mut addresses: Vec<IpAddr> = if_addrs::get_if_addrs()
        .map(|l| {
            l.into_iter()
                .filter(|i| !i.is_loopback())
                .map(|i| i.ip())
                .collect()
        })
        .unwrap_or_default();
    addresses.sort();
    addresses.dedup();
    // Documentation addresses: never reached, they only pick the default
    // route.
    Where {
        addresses,
        routes: [route_source("192.0.2.1:9"), route_source("[2001:db8::1]:9")],
    }
}

/// Starts watching the computer's network (once per process; needs a tokio
/// runtime): a change or a wake calls [`network_changed`].
pub(crate) fn watch_network() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async {
        let mut seen = tokio::task::spawn_blocking(where_now).await.ok();
        let (mut wall, mut mono) = (SystemTime::now(), Instant::now());
        let mut tick = tokio::time::interval(NETWORK_CHECK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let now = tokio::task::spawn_blocking(where_now).await.ok();
            let (w, m) = (SystemTime::now(), Instant::now());
            let woke = opnterm_core::wake::slept(wall, w, m - mono);
            (wall, mono) = (w, m);
            if woke || now != seen {
                network_changed();
            }
            seen = now;
        }
    });
}

/// Whether a key for `address:port` is saved.
fn has_saved_key(known: &[KnownHostEntry], address: &str, port: u16) -> bool {
    let address = address.trim().to_lowercase();
    known
        .iter()
        .any(|k| k.port == port && k.host.to_lowercase() == address)
}

/// The SSH handshake (up to the host key check) for the first connection,
/// to `opts.host:opts.port`, made as `dialer` says. Also returns the name of
/// the network it went through, if any.
pub(crate) async fn first_hop(
    dialer: &Dialer,
    opts: SshConnectOptions,
    prompter: Arc<dyn Prompter>,
) -> Result<(Handshake, Option<String>), ConnectError> {
    let Dialer::Network { network, .. } = dialer else {
        return direct(&opts, prompter, KeyCheck::Ask, None)
            .await
            .map(|h| (h, None));
    };
    let name = Some(network.name.clone());
    if network.use_when == UseNetwork::Always
        || !has_saved_key(&opts.known_hosts, &opts.host, opts.port)
    {
        return through(dialer, opts, prompter).await.map(|h| (h, name));
    }
    watch_network();
    let k = key(network.id, &opts.host, opts.port);
    let remembered = last().get(&k).copied();
    match remembered {
        Some(Way::Direct) => {
            let tried = direct(&opts, prompter.clone(), KeyCheck::SavedOnly, None).await;
            if let Ok(h) = tried {
                return Ok((h, None));
            }
        }
        Some(Way::Network) => match through(dialer, opts.clone(), prompter.clone()).await {
            Ok(h) => return Ok((h, name)),
            // The trusted path showed a key: that is the answer, a
            // changed key included.
            Err(
                e @ ConnectError::Ssh(SshError::HostKeyMismatch { .. } | SshError::HostKeyRejected),
            ) => {
                return Err(e);
            }
            Err(_) => {}
        },
        None => {}
    }
    last().remove(&k);
    let (h, route) = race(dialer, opts, prompter).await?;
    last().insert(k, route);
    Ok((h, if route == Way::Network { name } else { None }))
}

/// A TCP connection to `opts.host:opts.port` and the handshake over it.
/// `tcp_up` hears when the TCP connection is made.
async fn direct(
    opts: &SshConnectOptions,
    prompter: Arc<dyn Prompter>,
    check: KeyCheck,
    tcp_up: Option<oneshot::Sender<()>>,
) -> Result<Handshake, ConnectError> {
    // The same error as `SshClient::connect_tcp` gave before.
    let stream = tokio::net::TcpStream::connect((opts.host.as_str(), opts.port))
        .await
        .map_err(|e| ConnectError::Ssh(SshError::Io(e.to_string())))?;
    let _ = stream.set_nodelay(true);
    if let Some(up) = tcp_up {
        let _ = up.send(());
    }
    SshClient::handshake(stream, opts.clone(), prompter, check)
        .await
        .map_err(ConnectError::Ssh)
}

/// The handshake through the network. The network is the trusted path: an
/// unknown key is asked about, a changed one is reported.
async fn through(
    dialer: &Dialer,
    opts: SshConnectOptions,
    prompter: Arc<dyn Prompter>,
) -> Result<Handshake, ConnectError> {
    let stream = dialer
        .dial(&opts.host, opts.port)
        .await?
        .ok_or_else(|| ConnectError::Io("no network to go through".into()))?;
    SshClient::handshake(stream, opts, prompter, KeyCheck::Ask)
        .await
        .map_err(ConnectError::Ssh)
}

/// Why the direct try failed, in words that name neither the key nor the
/// address.
fn direct_failure(e: &ConnectError) -> String {
    match e {
        ConnectError::Ssh(SshError::HostKeyMismatch { .. } | SshError::HostKeyRejected) => {
            "another machine answered (not the saved host key)".into()
        }
        e => e.to_string(),
    }
}

/// Both failed: the error names both.
fn both(direct: &ConnectError, network: ConnectError) -> ConnectError {
    ConnectError::Paths {
        direct: direct_failure(direct),
        network: Box::new(network),
    }
}

/// The direct try with its head start, the network alongside once due.
async fn race(
    dialer: &Dialer,
    opts: SshConnectOptions,
    prompter: Arc<dyn Prompter>,
) -> Result<(Handshake, Way), ConnectError> {
    let (up_tx, mut up_rx) = oneshot::channel();
    let direct_try = async {
        tokio::time::timeout(
            DIRECT_TIMEOUT,
            direct(&opts, prompter.clone(), KeyCheck::SavedOnly, Some(up_tx)),
        )
        .await
        .unwrap_or_else(|_| Err(timed_out()))
    };
    tokio::pin!(direct_try);
    let head = tokio::time::sleep(HEAD_START);
    tokio::pin!(head);
    let answer = tokio::time::sleep(DIRECT_ANSWER);
    tokio::pin!(answer);
    let mut tcp_up = false;

    // The direct try alone, for its head start.
    let direct_result = loop {
        tokio::select! {
            r = &mut direct_try => break Some(r),
            _ = &mut head, if !tcp_up => break None,
            _ = &mut answer => break None,
            up = &mut up_rx, if !tcp_up => tcp_up = up.is_ok(),
        }
    };
    let network_try = through(dialer, opts.clone(), prompter.clone());
    match direct_result {
        Some(Ok(h)) => Ok((h, Way::Direct)),
        // It failed early: the network alone.
        Some(Err(d)) => match network_try.await {
            Ok(h) => Ok((h, Way::Network)),
            Err(n) => Err(both(&d, n)),
        },
        // Both, the first whose key passes wins.
        None => {
            tokio::pin!(network_try);
            let mut direct_err: Option<ConnectError> = None;
            let mut network_err: Option<ConnectError> = None;
            loop {
                tokio::select! {
                    r = &mut direct_try, if direct_err.is_none() => match r {
                        Ok(h) => return Ok((h, Way::Direct)),
                        Err(e) => direct_err = Some(e),
                    },
                    r = &mut network_try, if network_err.is_none() => match r {
                        Ok(h) => return Ok((h, Way::Network)),
                        Err(e) => network_err = Some(e),
                    },
                }
                if let (Some(d), Some(n)) = (&direct_err, &network_err) {
                    return Err(both(d, n.clone()));
                }
            }
        }
    }
}
