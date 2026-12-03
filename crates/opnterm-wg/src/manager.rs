// SPDX-License-Identifier: GPL-3.0-or-later
//! [`NetworkManager`]: the app's running networks. A network starts when a
//! connection needs it and stops after [`IDLE_STOP`] with nothing open. It
//! re-handshakes once after the computer wakes, and each network's status
//! is published on a `watch` channel for the settings page and the status
//! bar.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};

use opnterm_core::ids::NetworkId;
use opnterm_core::network::{Network, NetworkKey};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::device::{HANDSHAKE_TIMEOUT, Status, Tunnel, TunnelConfig, TunnelStats, WgError};
use crate::stream::WgStream;

/// A network with nothing open for this long is stopped.
pub const IDLE_STOP: Duration = Duration::from_secs(5 * 60);
/// How often each running network is looked at: status, idle, wake.
const SUPERVISE: Duration = Duration::from_secs(1);

/// Where a network is, for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkStatus {
    /// Not running (never started, idle, or stopped).
    Stopped,
    /// Waiting for the endpoint to answer.
    Handshaking,
    /// Keys agreed with the endpoint; traffic so far.
    Up(TunnelStats),
    /// It could not start or the endpoint never answered. The message is
    /// shown as it is.
    Failed(String),
}

/// One network's running tunnel, and tunnels it replaced that still carry
/// connections.
struct Slot {
    current: tokio::sync::Mutex<Option<Running>>,
    /// Tunnels whose network was changed while connections were open: they
    /// run until those close.
    retired: Mutex<Vec<Arc<Tunnel>>>,
    status: watch::Sender<NetworkStatus>,
}

struct Running {
    tunnel: Arc<Tunnel>,
    config: TunnelConfig,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The app's networks. Made once and shared (`Arc`); it needs a tokio
/// runtime for [`NetworkManager::dial`].
pub struct NetworkManager {
    slots: Mutex<HashMap<NetworkId, Arc<Slot>>>,
    handshake_timeout: Duration,
    idle_stop: Duration,
}

impl Default for NetworkManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkManager {
    pub fn new() -> Self {
        Self::with_timeouts(HANDSHAKE_TIMEOUT, IDLE_STOP)
    }

    /// Other waits than the defaults (the tests use short ones).
    pub fn with_timeouts(handshake_timeout: Duration, idle_stop: Duration) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            handshake_timeout,
            idle_stop,
        }
    }

    fn slot(&self, id: NetworkId) -> Arc<Slot> {
        lock(&self.slots)
            .entry(id)
            .or_insert_with(|| {
                Arc::new(Slot {
                    current: tokio::sync::Mutex::new(None),
                    retired: Mutex::new(Vec::new()),
                    status: watch::channel(NetworkStatus::Stopped).0,
                })
            })
            .clone()
    }

    /// A network's status, updated as it changes.
    pub fn status(&self, id: NetworkId) -> watch::Receiver<NetworkStatus> {
        self.slot(id).status.subscribe()
    }

    /// Opens a TCP connection to `host:port` through `network`, starting
    /// it if needed and waiting for its handshake. `host` may be a name,
    /// looked up through the network's name servers (see [`crate::dns`]).
    /// An address outside the network's allowed addresses is refused
    /// before anything is sent; a literal one before the network starts.
    pub async fn dial(
        &self,
        network: &Network,
        key: &NetworkKey,
        host: &str,
        port: u16,
    ) -> Result<WgStream, WgError> {
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = literal.parse::<IpAddr>()
            && !network.peer.allowed_ips.iter().any(|n| n.contains(&ip))
        {
            return Err(WgError::OutsideAllowed(ip));
        }
        let slot = self.slot(network.id);
        let tunnel = self.start(&slot, network, key).await?;
        let result = connect(&tunnel, host, port).await;
        settle(&slot, &tunnel, result.as_ref().err()).await;
        result
    }

    /// Starts `network` (if it is not running) and waits for its handshake,
    /// with nothing connected: Settings > Networks' Test. Like any network
    /// with no connection, it stops after the idle time.
    pub async fn up(&self, network: &Network, key: &NetworkKey) -> Result<(), WgError> {
        let slot = self.slot(network.id);
        let tunnel = self.start(&slot, network, key).await?;
        let result = tunnel.wait_up().await;
        settle(&slot, &tunnel, result.as_ref().err()).await;
        result
    }

    /// The running tunnel for `network`, started if there is none or its
    /// settings changed.
    async fn start(
        &self,
        slot: &Arc<Slot>,
        network: &Network,
        key: &NetworkKey,
    ) -> Result<Arc<Tunnel>, WgError> {
        let failed = |e: WgError| {
            slot.status
                .send_replace(NetworkStatus::Failed(e.to_string()));
            e
        };
        let mut config = TunnelConfig::new(network, key).map_err(failed)?;
        config.handshake_timeout = self.handshake_timeout;
        let mut current = slot.current.lock().await;
        if let Some(r) = &*current
            && r.config == config
            && !matches!(*r.tunnel.status().borrow(), Status::Stopped(_))
        {
            return Ok(r.tunnel.clone());
        }
        // The network was changed: connections already open keep the old
        // tunnel until they close.
        if let Some(old) = current.take()
            && old.tunnel.idle_for().is_none()
        {
            lock(&slot.retired).push(old.tunnel);
        }
        slot.status.send_replace(NetworkStatus::Handshaking);
        let tunnel = Arc::new(Tunnel::start(config.clone()).await.map_err(failed)?);
        *current = Some(Running {
            tunnel: tunnel.clone(),
            config,
        });
        tokio::spawn(supervise(
            Arc::downgrade(slot),
            Arc::downgrade(&tunnel),
            self.idle_stop,
        ));
        Ok(tunnel)
    }

    /// Stops a network now (the user stopped it, or it was deleted). Its
    /// open connections fail.
    pub async fn stop(&self, id: NetworkId) {
        let slot = self.slot(id);
        let old = slot.current.lock().await.take();
        let retired = std::mem::take(&mut *lock(&slot.retired));
        drop((old, retired));
        slot.status.send_replace(NetworkStatus::Stopped);
    }

    /// The computer changed networks (Wi-Fi, cable, VPN): every running
    /// network moves to a new UDP socket and handshakes again. Open
    /// connections carry on.
    pub fn network_changed(&self) {
        let slots: Vec<Arc<Slot>> = lock(&self.slots).values().cloned().collect();
        for slot in slots {
            // Locked: a start is under way, which handshakes anyway.
            if let Ok(current) = slot.current.try_lock()
                && let Some(r) = &*current
            {
                r.tunnel.nudge();
            }
            for t in lock(&slot.retired).iter() {
                t.nudge();
            }
        }
    }
}

/// Looks `host` up and connects to the first of its addresses that the
/// network reaches and that answers.
async fn connect(tunnel: &Tunnel, host: &str, port: u16) -> Result<WgStream, WgError> {
    let found = tunnel.lookup(host).await?;
    let addrs: Vec<IpAddr> = found
        .addrs
        .iter()
        .copied()
        .filter(|a| tunnel.allows(*a))
        .collect();
    if addrs.is_empty() {
        return Err(WgError::OutsideAllowed(found.addrs[0]));
    }
    let mut last = None;
    for ip in addrs {
        match tunnel.connect(SocketAddr::new(ip, port)).await {
            Ok(s) => return Ok(s),
            // The network itself is the problem: other addresses won't help.
            Err(e @ (WgError::NoHandshake { .. } | WgError::Stopped(_))) => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("at least one address was tried"))
}

/// After a dial or an `up`: publishes the status, or after no handshake
/// stops the tunnel, so the next attempt starts afresh (new socket, the
/// endpoint's name looked up again).
async fn settle(slot: &Slot, tunnel: &Arc<Tunnel>, error: Option<&WgError>) {
    match error {
        None => publish(slot, tunnel),
        Some(e @ WgError::NoHandshake { .. }) => {
            let mut current = slot.current.lock().await;
            if current
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(&r.tunnel, tunnel))
            {
                *current = None;
                slot.status
                    .send_replace(NetworkStatus::Failed(e.to_string()));
            }
        }
        Some(_) => {}
    }
}

/// Publishes the tunnel's status as the network's.
fn publish(slot: &Slot, tunnel: &Tunnel) {
    let now = match &*tunnel.status().borrow() {
        Status::Handshaking => NetworkStatus::Handshaking,
        Status::Up => NetworkStatus::Up(tunnel.stats()),
        Status::Stopped(_) => NetworkStatus::Stopped,
    };
    slot.status.send_if_modified(|s| {
        let changed = *s != now;
        *s = now;
        changed
    });
}

/// Watches one tunnel until it is no longer used: publishes its status,
/// handshakes again after a wake, and stops it once idle.
async fn supervise(slot: Weak<Slot>, tunnel: Weak<Tunnel>, idle_stop: Duration) {
    let mut status = match tunnel.upgrade() {
        Some(t) => t.status(),
        None => return,
    };
    let mut tick = tokio::time::interval(SUPERVISE);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (mut wall, mut mono) = (SystemTime::now(), Instant::now());
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            changed = status.changed() => if changed.is_err() { return },
        }
        let (Some(slot), Some(tunnel)) = (slot.upgrade(), tunnel.upgrade()) else {
            return;
        };
        let (w, m) = (SystemTime::now(), Instant::now());
        if opnterm_core::wake::slept(wall, w, m - mono) {
            // Once, not a burst: the endpoint has likely forgotten us and
            // the computer may be on another network.
            tunnel.nudge();
        }
        (wall, mono) = (w, m);

        let retired = {
            let mut retired = lock(&slot.retired);
            let at = retired.iter().position(|t| Arc::ptr_eq(t, &tunnel));
            if let Some(i) = at
                && tunnel.idle_for().is_some()
            {
                // Its last connection closed: it goes now.
                retired.swap_remove(i);
                return;
            }
            at.is_some()
        };
        if retired {
            continue;
        }
        // Busy: a start or a stop holds it; look again next tick.
        let Ok(mut current) = slot.current.try_lock() else {
            continue;
        };
        if !current
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(&r.tunnel, &tunnel))
        {
            // Stopped or failed meanwhile; nothing more to do.
            return;
        }
        if tunnel.idle_for().is_some_and(|d| d >= idle_stop) {
            *current = None;
            slot.status.send_replace(NetworkStatus::Stopped);
            return;
        }
        drop(current);
        publish(&slot, &tunnel);
    }
}
