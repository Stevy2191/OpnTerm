// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(unsafe_code)]
//! Finds devices on a subnet for "Scan network": this machine's interfaces,
//! whether a subnet is reachable, and a sweep that pings every address and
//! tries the ports OpnTerm can connect to.
//!
//! - **Ping** uses an unprivileged ICMP socket (`SOCK_DGRAM`), which macOS
//!   allows without admin rights. Where it is not allowed (some Linux
//!   setups) the scan carries on with ports only and says so.
//! - **Ports**: many devices drop ping, so a device also counts as found
//!   when one of the probed ports accepts a connection, or refuses it
//!   (a refusal means something answered at that address).
//! - **Names** come from reverse DNS.
//! - **MAC addresses** come from the system's neighbour table, read after
//!   the sweep (its packets fill the table), for devices on a directly
//!   attached subnet; the **manufacturer** from the built-in IEEE registry.
//!
//! Scans run only when the user starts one, on the addresses they chose,
//! and nothing is sent anywhere else.

mod icmp;
pub mod mac;
pub mod neigh;
pub mod oui;
pub mod targets;

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

/// "this Mac" / "this computer" (opnterm-core has the same words; this crate
/// does not depend on it).
const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this computer"
};

pub use mac::{MacAddr, Vendor, vendor_of};
pub use neigh::{Neighbour, attach_neighbours};
pub use targets::{MAX_TARGETS, Network, Targets, mask, prefix_of};

/// Ports probed by default: SSH, Telnet, and common management ports that
/// show a device is there (web UI, RDP).
pub const DEFAULT_PORTS: &[u16] = &[22, 23, 80, 443, 3389];

/// One IPv4 network interface of this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    /// The system name (`en0`, `utun3`).
    pub name: String,
    pub addr: Ipv4Addr,
    pub network: Network,
}

impl Interface {
    /// "en0 · 192.168.1.0/24".
    pub fn label(&self) -> String {
        format!("{} \u{b7} {}", self.name, self.network)
    }
}

/// This machine's IPv4 interfaces that can reach other devices (no
/// loopback, no self-assigned 169.254 addresses), sorted by name.
pub fn interfaces() -> Vec<Interface> {
    let mut out: Vec<Interface> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() && !v4.ip.is_link_local() => {
                let prefix = prefix_of(v4.netmask).unwrap_or(32);
                Some(Interface {
                    name: i.name,
                    addr: v4.ip,
                    network: Network::new(v4.ip, prefix)?,
                })
            }
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.addr.cmp(&b.addr)));
    out
}

/// Whether this machine can reach an address, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// On the subnet of one of the interfaces.
    Direct { interface: String },
    /// Through a router or VPN, leaving from `source` (on `interface` when
    /// known).
    Routed {
        interface: Option<String>,
        source: Ipv4Addr,
    },
    /// No route; the text says why.
    Unreachable(String),
}

impl Reach {
    /// A sentence for the dialog.
    pub fn describe(&self, target: &str) -> String {
        match self {
            Reach::Direct { interface } => {
                format!("{target} is on {THIS_COMPUTER}\u{2019}s network ({interface}).")
            }
            Reach::Routed {
                interface: Some(i),
                source,
            } => format!("{target} is reached through a router or VPN ({i}, from {source})."),
            Reach::Routed {
                interface: None,
                source,
            } => format!("{target} is reached through a router or VPN (from {source})."),
            Reach::Unreachable(why) => format!("{target} cannot be reached: {why}."),
        }
    }

    pub fn reachable(&self) -> bool {
        !matches!(self, Reach::Unreachable(_))
    }
}

/// How this machine would reach `addr`: asks the system which local
/// address it would send from (a UDP "connect" sends nothing), then
/// matches that against `ifaces`.
pub fn reach(addr: Ipv4Addr, ifaces: &[Interface]) -> Reach {
    if let Some(i) = ifaces.iter().find(|i| i.network.contains(addr)) {
        return Reach::Direct {
            interface: i.name.clone(),
        };
    }
    let source = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|s| {
            s.connect((addr, 9))?;
            s.local_addr()
        })
        .map(|a| a.ip());
    match source {
        Ok(IpAddr::V4(src)) if !src.is_unspecified() => Reach::Routed {
            interface: ifaces
                .iter()
                .find(|i| i.addr == src)
                .map(|i| i.name.clone()),
            source: src,
        },
        Ok(_) => Reach::Unreachable("no network interface can send there".into()),
        Err(e) if e.kind() == io::ErrorKind::NetworkUnreachable => {
            Reach::Unreachable("no route to that network".into())
        }
        Err(e) => Reach::Unreachable(e.to_string()),
    }
}

/// How a scan behaves.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub ports: Vec<u16>,
    /// How long one port connection may take.
    pub connect_timeout: Duration,
    /// How long to wait for ping replies after the last request.
    pub ping_wait: Duration,
    /// Connections in flight at once.
    pub concurrency: usize,
    /// Pause between ping requests, to stay gentle on the network.
    pub ping_interval: Duration,
    /// Whether to look up names.
    pub resolve_names: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            ports: DEFAULT_PORTS.to_vec(),
            connect_timeout: Duration::from_millis(800),
            ping_wait: Duration::from_millis(1500),
            concurrency: 128,
            ping_interval: Duration::from_millis(2),
            resolve_names: true,
        }
    }
}

/// A device that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub addr: Ipv4Addr,
    /// From reverse DNS.
    pub name: Option<String>,
    /// It answered ping.
    pub ping: bool,
    /// Probed ports that accepted a connection, ascending.
    pub open_ports: Vec<u16>,
    /// From the neighbour table; only for a directly attached subnet.
    pub mac: Option<MacAddr>,
    /// From `mac`.
    pub vendor: Option<Vendor>,
    /// Found only through the neighbour table: it answered ARP but neither
    /// ping nor a port.
    pub arp_only: bool,
}

/// What a running scan reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEvent {
    /// `done` of `total` addresses checked.
    Progress { done: usize, total: usize },
    /// Looking up the names of the devices found.
    Resolving,
    /// The scan finished: the devices found, by address.
    Finished {
        devices: Vec<Device>,
        /// False when ping was not available and only ports were tried.
        ping_available: bool,
        /// Nearly every address refused connections, which a firewall in
        /// the way does on its own; refusals were not counted as devices.
        refusals_ignored: bool,
    },
}

/// Scans `targets`, reporting through `events`. Abort the task to cancel.
pub async fn scan(targets: Vec<Ipv4Addr>, opts: ScanOptions, events: mpsc::Sender<ScanEvent>) {
    let total = targets.len();
    let _ = events.send(ScanEvent::Progress { done: 0, total }).await;

    // Kept to add devices that answer only ARP, after the sweep.
    let scanned = targets.clone();
    // Where the neighbour table has no states (macOS), what it held before
    // the sweep tells which entries the sweep confirmed.
    let before = if neigh::SNAPSHOT_BEFORE {
        tokio::task::spawn_blocking(neigh::read_table).await.ok()
    } else {
        None
    };
    // Ping runs alongside the port probes.
    let pinged: Arc<Mutex<HashSet<Ipv4Addr>>> = Arc::default();
    let ping = tokio::spawn(icmp::sweep(
        targets.clone(),
        opts.ping_interval,
        opts.ping_wait,
        pinged.clone(),
    ));

    let sem = Arc::new(Semaphore::new(opts.concurrency.max(1)));
    let mut probes = JoinSet::new();
    for addr in targets {
        let (sem, ports, timeout) = (sem.clone(), opts.ports.clone(), opts.connect_timeout);
        probes.spawn(probe_host(addr, ports, timeout, sem));
    }
    let mut answered: BTreeMap<Ipv4Addr, Vec<u16>> = BTreeMap::new();
    let mut done: usize = 0;
    while let Some(r) = probes.join_next().await {
        done += 1;
        if let Ok(p) = r
            && p.answered
        {
            answered.insert(p.addr, p.open);
        }
        if done.is_multiple_of(8) || done == total {
            let _ = events.try_send(ScanEvent::Progress { done, total });
        }
    }
    let ping_available = ping.await.unwrap_or(false);
    let pinged = std::mem::take(&mut *pinged.lock().unwrap_or_else(|e| e.into_inner()));
    let refusal_only = answered
        .iter()
        .filter(|(a, open)| open.is_empty() && !pinged.contains(a))
        .count();
    let refusals_ignored = refusals_unreliable(refusal_only, total);
    if refusals_ignored {
        answered.retain(|a, open| !open.is_empty() || pinged.contains(a));
    }
    for addr in &pinged {
        answered.entry(*addr).or_default();
    }

    let mut devices: Vec<Device> = answered
        .into_iter()
        .map(|(addr, open_ports)| Device {
            addr,
            name: None,
            ping: pinged.contains(&addr),
            open_ports,
            mac: None,
            vendor: None,
            arp_only: false,
        })
        .collect();
    // The sweep made the system ask for each address's MAC (ARP), so the
    // table now has entries for the devices that answered it.
    let (table, ifaces) = tokio::task::spawn_blocking(|| {
        oui::table();
        (neigh::read_table(), interfaces())
    })
    .await
    .unwrap_or_default();
    // Linux may still be confirming some entries: give them a few seconds.
    let target_set: HashSet<Ipv4Addr> = scanned.iter().copied().collect();
    let known: HashSet<Ipv4Addr> = devices.iter().map(|d| d.addr).collect();
    let table = neigh::settle(
        table,
        neigh::read_table,
        &target_set,
        &known,
        Duration::from_secs(6),
    )
    .await;
    attach_neighbours(&mut devices, before.as_deref(), &table, &scanned, &ifaces);
    if opts.resolve_names && !devices.is_empty() {
        let _ = events.send(ScanEvent::Resolving).await;
        resolve_names(&mut devices).await;
    }
    let _ = events
        .send(ScanEvent::Finished {
            devices,
            ping_available,
            refusals_ignored,
        })
        .await;
}

/// Whether `refusal_only` addresses (that only refused connections) out of
/// `total` look like a firewall answering for everyone rather than real
/// devices: at least 16 addresses scanned and over 90% refused.
pub fn refusals_unreliable(refusal_only: usize, total: usize) -> bool {
    total >= 16 && refusal_only * 10 > total * 9
}

/// The result of probing one address's ports.
struct HostProbe {
    addr: Ipv4Addr,
    /// Something answered: a port accepted or refused a connection.
    answered: bool,
    open: Vec<u16>,
}

async fn probe_host(
    addr: Ipv4Addr,
    ports: Vec<u16>,
    timeout: Duration,
    sem: Arc<Semaphore>,
) -> HostProbe {
    let mut set = JoinSet::new();
    for port in ports {
        let sem = sem.clone();
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            (
                port,
                probe_port(SocketAddr::from((addr, port)), timeout).await,
            )
        });
    }
    let mut open = Vec::new();
    let mut answered = false;
    while let Some(Ok((port, state))) = set.join_next().await {
        match state {
            PortState::Open => {
                open.push(port);
                answered = true;
            }
            PortState::Refused => answered = true,
            PortState::Silent => {}
        }
    }
    open.sort_unstable();
    HostProbe {
        addr,
        answered,
        open,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortState {
    Open,
    /// The address answered with a refusal: a device is there.
    Refused,
    /// No answer in time, or unreachable.
    Silent,
}

/// Tries one TCP connection and closes it straight away.
pub async fn probe_port(addr: SocketAddr, timeout: Duration) -> PortState {
    match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
        Ok(Ok(_stream)) => PortState::Open,
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => PortState::Refused,
        _ => PortState::Silent,
    }
}

/// Reverse DNS for each device, a few at a time, each limited to 2 s.
async fn resolve_names(devices: &mut [Device]) {
    let sem = Arc::new(Semaphore::new(16));
    let mut set = JoinSet::new();
    for (i, d) in devices.iter().enumerate() {
        let (addr, sem) = (d.addr, sem.clone());
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let lookup = tokio::task::spawn_blocking(move || {
                dns_lookup::lookup_addr(&IpAddr::V4(addr)).ok()
            });
            let name = tokio::time::timeout(Duration::from_secs(2), lookup)
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten()
                .filter(|n| n.parse::<IpAddr>().is_err());
            (i, name.map(|n| n.trim_end_matches('.').to_string()))
        });
    }
    while let Some(Ok((i, name))) = set.join_next().await {
        devices[i].name = name;
    }
}
