// SPDX-License-Identifier: GPL-3.0-or-later
//! How the first connection to a host is made: directly, or through one of
//! the workspace's WireGuard networks. Jump-host channels after the first
//! hop and proxy commands are not affected: a proxy command makes the first
//! connection itself, and the network is not used.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use opnterm_core::network::{Network, NetworkKey, UseNetwork};
use opnterm_metrics::status::CheckError;
pub use opnterm_wg::{NetworkManager, NetworkStatus, TunnelStats, WgError, WgStream};

use crate::ConnectError;

static SHARED: LazyLock<Arc<NetworkManager>> = LazyLock::new(|| Arc::new(NetworkManager::new()));

/// The app's networks: one manager per process, so every tab, tunnel and
/// status check of a network shares its one tunnel.
pub fn shared_manager() -> Arc<NetworkManager> {
    SHARED.clone()
}

/// Makes the first TCP connection to a host.
// Made once per connection and kept in a `Target`, which is large anyway.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Default)]
pub enum Dialer {
    #[default]
    Direct,
    /// Through a WireGuard network. `key` is this device's key for it;
    /// `None` until this device has made or imported one.
    Network {
        manager: Arc<NetworkManager>,
        network: Network,
        key: Option<NetworkKey>,
    },
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct => f.write_str("Direct"),
            // The key stays out of logs.
            Self::Network { network, key, .. } => f
                .debug_struct("Network")
                .field("network", &network.name)
                .field("has_key", &key.is_some())
                .finish(),
        }
    }
}

/// Why a connection through a network failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkError {
    /// This device has no key for the network yet.
    NoKey,
    Wg(WgError),
}

impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoKey => f.write_str(
                "this device has no key for the network yet: add this device to it in \
                 Settings, Networks",
            ),
            // The messages start a sentence; here they follow a colon.
            Self::Wg(e) => {
                let text = e.to_string();
                let mut chars = text.chars();
                match chars.next() {
                    Some(c) => write!(f, "{}{}", c.to_lowercase(), chars.as_str()),
                    None => Ok(()),
                }
            }
        }
    }
}

impl Dialer {
    /// Through `network` with the shared manager.
    pub fn network(network: Network, key: Option<NetworkKey>) -> Dialer {
        Dialer::Network {
            manager: shared_manager(),
            network,
            key,
        }
    }

    /// The network's name, when there is one.
    pub fn network_name(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::Network { network, .. } => Some(&network.name),
        }
    }

    /// A connection to `host:port` through the network; `Ok(None)` for a
    /// direct dialer (the caller connects as it always did).
    pub(crate) async fn dial(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Option<WgStream>, ConnectError> {
        let Self::Network {
            manager,
            network,
            key,
        } = self
        else {
            return Ok(None);
        };
        let failed = |error| ConnectError::Network {
            network: network.name.clone(),
            error,
        };
        let key = key.as_ref().ok_or_else(|| failed(NetworkError::NoKey))?;
        manager
            .dial(network, key, host, port)
            .await
            .map(Some)
            .map_err(|e| failed(NetworkError::Wg(e)))
    }
}

/// The Dashboard's up/down check for a host behind a network: a TCP
/// connection through it, closed at once. Like
/// [`opnterm_metrics::status::tcp_check`], it returns how long the
/// connection took.
///
/// With a network used "Only when away", the host is up if either way
/// reaches it: directly first (for [`HEAD_START`](crate::HEAD_START), so at
/// home the network is not started), then through the network. There is no
/// host key here, so a direct answer only says something answers there.
pub async fn tcp_check_via(
    dialer: &Dialer,
    address: &str,
    port: u16,
    timeout: Duration,
) -> Result<Duration, CheckError> {
    let start = Instant::now();
    if let Dialer::Network { network, .. } = dialer
        && network.use_when == UseNetwork::OnlyWhenAway
    {
        let head = crate::HEAD_START.min(timeout);
        if let Ok(took) = opnterm_metrics::status::tcp_check(address, port, head).await {
            return Ok(took);
        }
    }
    let timeout = timeout.saturating_sub(start.elapsed());
    let dialed = tokio::time::timeout(timeout, dialer.dial(address, port)).await;
    match dialed {
        Err(_) => Err(CheckError::TimedOut),
        Ok(Ok(Some(stream))) => {
            let took = start.elapsed();
            drop(stream);
            Ok(took)
        }
        Ok(Ok(None)) => opnterm_metrics::status::tcp_check(address, port, timeout).await,
        Ok(Err(ConnectError::Network {
            error: NetworkError::Wg(e),
            ..
        })) => Err(match e {
            WgError::Refused(_) => CheckError::Refused,
            WgError::TimedOut(_) | WgError::NoHandshake { .. } => CheckError::TimedOut,
            WgError::Dns { why, .. } => CheckError::Resolve(why),
            other => CheckError::Other(other.to_string()),
        }),
        Ok(Err(e)) => Err(CheckError::Other(e.to_string())),
    }
}

/// One step of Settings > Networks' Test and how it went (`Ok`: a short
/// note such as "in 0.3 s").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestStep {
    pub what: String,
    pub result: Result<String, String>,
}

/// How long the Test's connection to a host may take.
const TEST_CONNECT: Duration = Duration::from_secs(15);

fn took(start: Instant) -> String {
    let d = start.elapsed();
    if d < Duration::from_secs(1) {
        format!("in {} ms", d.as_millis())
    } else {
        format!("in {:.1} s", d.as_secs_f32())
    }
}

/// Settings > Networks' Test: this device's key, the handshake with the
/// endpoint, then (if `host` is given) a TCP connection to it through the
/// network, closed at once. Each step is reported as it ends; the test
/// stops at the first that fails. The direct way is never tried here,
/// whatever "Use this network" says.
pub async fn test_network(
    manager: &NetworkManager,
    network: &Network,
    key: Option<&NetworkKey>,
    host: Option<(&str, u16)>,
    mut report: impl FnMut(TestStep),
) {
    let Some(key) = key else {
        report(TestStep {
            what: "This device\u{2019}s key".into(),
            result: Err(
                "this device has no key for the network yet: add this device to \
                         your router first"
                    .into(),
            ),
        });
        return;
    };
    report(TestStep {
        what: "This device\u{2019}s key".into(),
        result: Ok("found".into()),
    });
    let start = Instant::now();
    let up = manager.up(network, key).await;
    let failed = up.is_err();
    report(TestStep {
        what: format!("Handshake with {}", network.peer.endpoint),
        result: up
            .map(|()| took(start))
            .map_err(|e| NetworkError::Wg(e).to_string()),
    });
    let Some((host, port)) = host.filter(|_| !failed) else {
        return;
    };
    let start = Instant::now();
    let dialed = tokio::time::timeout(TEST_CONNECT, manager.dial(network, key, host, port)).await;
    let result = match dialed {
        Ok(Ok(stream)) => {
            drop(stream);
            Ok(took(start))
        }
        Ok(Err(e)) => Err(NetworkError::Wg(e).to_string()),
        Err(_) => Err(format!("no answer in {} s", TEST_CONNECT.as_secs())),
    };
    report(TestStep {
        what: format!("Connection to {host} port {port}"),
        result,
    });
}
