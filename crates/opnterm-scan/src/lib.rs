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
//! - **Names** are asked of the devices found, all at once: Bonjour,
//!   NetBIOS, UPnP, SNMP (when turned on) and reverse DNS ([`names`]).
//! - **Banners** for the device-type guess ([`banner`]): the SSH version
//!   line, read on the port probe's own connection, and the web page
//!   title and `Server` header of open HTTP ports. Ping replies give the
//!   received TTL where the system hands over the IP header (macOS).
//! - **MAC addresses** come from the system's neighbour table, read after
//!   the sweep (its packets fill the table), for devices on a directly
//!   attached subnet; the **manufacturer** from the built-in IEEE registry.
//!
//! - **Switches** ([`snmp`], [`topology`]): SNMP walks of managed switches
//!   for their LLDP and CDP neighbours and forwarding tables.
//!
//! Scans run only when the user starts one, on the addresses they chose,
//! and nothing is sent anywhere else.

pub mod banner;
mod icmp;
pub mod mac;
pub mod names;
pub mod neigh;
pub mod netinfo;
pub mod oui;
pub mod snmp;
pub mod targets;
pub mod topology;
pub mod wol;

use std::collections::{BTreeMap, HashMap, HashSet};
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

pub use banner::HttpInfo;
pub use mac::{MacAddr, MacSource, Vendor, vendor_of};
pub use names::{NameSource, UpnpInfo, best_name};
pub use neigh::{Neighbour, attach_neighbours};
pub use targets::{MAX_TARGETS, Network, Targets, mask, prefix_of};

/// Ports probed by default: SSH, Telnet, and common management ports that
/// show a device is there (web UI, RDP).
pub const DEFAULT_PORTS: &[u16] = &[22, 23, 80, 443, 3389];

/// The "Common 100" preset: the 100 TCP ports most often found open
/// (after nmap's frequency table), ascending.
pub const COMMON_PORTS: [u16; 100] = [
    7, 9, 13, 21, 22, 23, 25, 26, 37, 53, 79, 80, 81, 88, 106, 110, 111, 113, 119, 135, 139, 143,
    144, 179, 199, 389, 427, 443, 444, 445, 465, 513, 514, 515, 543, 544, 548, 554, 587, 631, 646,
    873, 990, 993, 995, 1025, 1026, 1027, 1028, 1029, 1110, 1433, 1720, 1723, 1755, 1900, 2000,
    2001, 2049, 2121, 2717, 3000, 3128, 3306, 3389, 3986, 4899, 5000, 5009, 5051, 5060, 5101, 5190,
    5357, 5432, 5631, 5666, 5800, 5900, 6000, 6001, 6646, 7070, 8000, 8008, 8009, 8080, 8081, 8443,
    8888, 9100, 9999, 10000, 32768, 49152, 49153, 49154, 49155, 49156, 49157,
];

/// Pings `addr` once (unprivileged ICMP): the round-trip time, `Ok(None)`
/// when no reply came within `timeout`, or an error when ping is not
/// available here. `seq` tells successive pings apart.
pub async fn ping(addr: Ipv4Addr, seq: u16, timeout: Duration) -> io::Result<Option<Duration>> {
    icmp::ping_once(addr, seq, timeout).await
}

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
    /// Ask SNMP devices for their names, with this community string. Off
    /// (`None`) unless the user turns it on for a scan.
    pub snmp: Option<Community>,
}

/// An SNMP community string. It works like a password, so it is never
/// printed in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Community(pub String);

impl std::fmt::Debug for Community {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Community(\u{2026})")
    }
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
            snmp: None,
        }
    }
}

/// A device that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub addr: Ipv4Addr,
    /// Every name found, with where it came from, grouped by source in
    /// [`NameSource`] order. [`Device::best_name`] picks the one to show.
    pub names: Vec<(NameSource, String)>,
    /// mDNS service types it advertises (`_airplay._tcp`), sorted.
    pub services: Vec<String>,
    /// What its UPnP description says (model, manufacturer).
    pub upnp: Option<UpnpInfo>,
    /// Its Bonjour host names (`nas`, from `nas.local`), cleaned.
    pub mdns_hosts: Vec<String>,
    /// Its NetBIOS workgroup.
    pub workgroup: Option<String>,
    /// Its SNMP `sysDescr`.
    pub sys_descr: Option<String>,
    /// The model it announces over Bonjour (`MacBookPro18,3`), cleaned.
    pub model: Option<String>,
    /// The OS version it announces over Bonjour (`15`, `15.1`), cleaned.
    pub os_version: Option<String>,
    /// It answered ping.
    pub ping: bool,
    /// The round-trip time of its first ping reply.
    pub rtt: Option<Duration>,
    /// The TTL its first ping reply arrived with, where the system tells
    /// (macOS; not Linux).
    pub ttl: Option<u8>,
    /// The SSH version line one of its open ports sent
    /// (`SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13`).
    pub ssh_banner: Option<String>,
    /// The port that sent it.
    pub ssh_port: Option<u16>,
    /// What its web servers on ports 80 and 8080 say, by port.
    pub http: Vec<HttpInfo>,
    /// Probed ports that accepted a connection, ascending.
    pub open_ports: Vec<u16>,
    /// From the neighbour table on a directly attached subnet; across a
    /// router, from SNMP, NetBIOS or UPnP (#54).
    pub mac: Option<MacAddr>,
    /// Where `mac` came from.
    pub mac_source: Option<MacSource>,
    /// From `mac`.
    pub vendor: Option<Vendor>,
    /// Found only through the neighbour table: it answered ARP but neither
    /// ping nor a port.
    pub arp_only: bool,
}

impl Device {
    /// A device at `addr` about which nothing is known yet.
    pub fn new(addr: Ipv4Addr) -> Device {
        Device {
            addr,
            names: Vec::new(),
            services: Vec::new(),
            upnp: None,
            mdns_hosts: Vec::new(),
            workgroup: None,
            sys_descr: None,
            model: None,
            os_version: None,
            ping: false,
            rtt: None,
            ttl: None,
            ssh_banner: None,
            ssh_port: None,
            http: Vec::new(),
            open_ports: Vec::new(),
            mac: None,
            mac_source: None,
            vendor: None,
            arp_only: false,
        }
    }

    /// The name to show, from the best source.
    pub fn best_name(&self) -> Option<&str> {
        best_name(&self.names)
    }

    /// Its host names, for matching saved hosts: the reverse DNS name,
    /// then the Bonjour host names (`nas.local`). Names a device picks for
    /// itself (Bonjour instances, UPnP, NetBIOS) are not host names.
    pub fn host_names(&self) -> Vec<String> {
        self.dns_name()
            .map(str::to_string)
            .into_iter()
            .chain(self.mdns_hosts.iter().map(|h| format!("{h}.local")))
            .collect()
    }

    /// Its reverse DNS name.
    pub fn dns_name(&self) -> Option<&str> {
        self.names
            .iter()
            .find(|(s, _)| *s == NameSource::Dns)
            .map(|(_, n)| n.as_str())
    }
}

/// What a running scan reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEvent {
    /// `done` of `total` addresses checked.
    Progress { done: usize, total: usize },
    /// During the sweep: a device has an open port or answered ping (or
    /// now both). Only its address, ports and ping are known yet.
    /// Addresses that only refused connections are not reported here;
    /// [`ScanEvent::Found`] gives the full list.
    Answered(Box<Device>),
    /// The sweep is done: the devices found, by address. Their names are
    /// being looked up; each change comes as [`ScanEvent::Updated`].
    Found { devices: Vec<Device> },
    /// A device found earlier, with a new name or other detail.
    Updated(Box<Device>),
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
    let pinged: Arc<Mutex<HashMap<Ipv4Addr, icmp::Reply>>> = Arc::default();
    let ping = tokio::spawn(icmp::sweep(
        targets.clone(),
        opts.ping_interval,
        opts.ping_wait,
        pinged.clone(),
    ));

    let sem = Arc::new(Semaphore::new(opts.concurrency.max(1)));
    let (opens_tx, mut opens_rx) = mpsc::unbounded_channel::<(Ipv4Addr, u16)>();
    let mut probes = JoinSet::new();
    for addr in targets {
        let (sem, ports, timeout) = (sem.clone(), opts.ports.clone(), opts.connect_timeout);
        probes.spawn(probe_host(addr, ports, timeout, sem, opens_tx.clone()));
    }
    drop(opens_tx);
    let mut answered: BTreeMap<Ipv4Addr, Vec<u16>> = BTreeMap::new();
    let mut banners: HashMap<Ipv4Addr, (u16, String)> = HashMap::new();
    // What has been reported as it came in, to report only changes.
    let mut live: HashMap<Ipv4Addr, Device> = HashMap::new();
    let mut done: usize = 0;
    loop {
        let mut changed: Vec<Ipv4Addr> = Vec::new();
        let r = tokio::select! {
            // A port found open before its address is finished: shown at
            // once, so a long scan streams its results.
            Some((addr, port)) = opens_rx.recv() => {
                let d = live.entry(addr).or_insert_with(|| Device::new(addr));
                if let Err(i) = d.open_ports.binary_search(&port) {
                    d.open_ports.insert(i, port);
                    changed.push(addr);
                }
                None
            }
            r = probes.join_next() => match r {
                Some(r) => Some(r),
                None => break,
            },
        };
        let finished = r.is_some();
        if finished {
            done += 1;
        }
        if let Some(Ok(p)) = r
            && p.answered
        {
            // Only an open port is reported now: an address that only
            // refused may be a firewall answering for it, which only the
            // end of the sweep can tell (it comes with `Found`).
            if !p.open.is_empty() || live.contains_key(&p.addr) {
                let d = live.entry(p.addr).or_insert_with(|| Device::new(p.addr));
                d.open_ports = p.open.clone();
                d.ssh_banner = p.ssh.as_ref().map(|(_, b)| b.clone());
                d.ssh_port = p.ssh.as_ref().map(|(port, _)| *port);
                changed.push(p.addr);
            }
            if let Some(b) = p.ssh {
                banners.insert(p.addr, b);
            }
            answered.insert(p.addr, p.open);
        }
        // Ping replies that came in meanwhile.
        let replies: Vec<(Ipv4Addr, icmp::Reply)> = pinged
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(a, r)| (*a, *r))
            .collect();
        for (addr, reply) in replies {
            let d = live.entry(addr).or_insert_with(|| Device::new(addr));
            if !d.ping {
                d.ping = true;
                d.rtt = Some(reply.rtt);
                d.ttl = reply.ttl;
                changed.push(addr);
            }
        }
        changed.sort_unstable();
        changed.dedup();
        for addr in changed {
            if let Some(d) = live.get(&addr) {
                let _ = events.send(ScanEvent::Answered(Box::new(d.clone()))).await;
            }
        }
        if finished && (done.is_multiple_of(8) || done == total) {
            let _ = events.try_send(ScanEvent::Progress { done, total });
        }
    }
    let ping_available = ping.await.unwrap_or(false);
    let pinged = std::mem::take(&mut *pinged.lock().unwrap_or_else(|e| e.into_inner()));
    let refusal_only = answered
        .iter()
        .filter(|(a, open)| open.is_empty() && !pinged.contains_key(a))
        .count();
    let refusals_ignored = refusals_unreliable(refusal_only, total);
    if refusals_ignored {
        answered.retain(|a, open| !open.is_empty() || pinged.contains_key(a));
    }
    for addr in pinged.keys() {
        answered.entry(*addr).or_default();
    }

    let mut devices: Vec<Device> = answered
        .into_iter()
        .map(|(addr, open_ports)| Device {
            ping: pinged.contains_key(&addr),
            rtt: pinged.get(&addr).map(|r| r.rtt),
            ttl: pinged.get(&addr).and_then(|r| r.ttl),
            ssh_port: banners.get(&addr).map(|(p, _)| *p),
            ssh_banner: banners.remove(&addr).map(|(_, b)| b),
            open_ports,
            ..Device::new(addr)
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
        let _ = events
            .send(ScanEvent::Found {
                devices: devices.clone(),
            })
            .await;
        let plan = names::Plan {
            addrs: devices.iter().map(|d| d.addr).collect(),
            // Multicast stays on the scanned subnet's own link.
            multicast_if: scanned
                .first()
                .and_then(|a| ifaces.iter().find(|i| i.network.contains(*a)))
                .map(|i| i.addr),
            dns: true,
            snmp: opts.snmp.as_ref().map(|c| c.0.clone()),
            http: devices
                .iter()
                .flat_map(|d| {
                    d.open_ports
                        .iter()
                        .filter(|p| banner::HTTP_PORTS.contains(p))
                        .map(|p| (d.addr, *p))
                })
                .collect(),
            routers: Vec::new(),
        };
        let mut plan = plan;
        // A routed subnet: this computer's gateways may know its devices'
        // MACs (their ARP tables, over SNMP, #54).
        if plan.snmp.is_some() && plan.multicast_if.is_none() {
            plan.routers = tokio::task::spawn_blocking(netinfo::gateways)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|g| g.addr)
                .collect();
        }
        look_up_names(&mut devices, plan, &events).await;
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
    /// The SSH version line an open port sent (port 22's first).
    ssh: Option<(u16, String)>,
}

/// Probes `ports` of `addr`. At most `sem`'s permits' worth of probes exist
/// at a time (a permit is taken before a probe is spawned), so a scan of
/// all 65535 ports holds only a few hundred tasks, not one per port. Each
/// open port is sent to `opens` as it is found, so a long scan shows its
/// results while it runs.
async fn probe_host(
    addr: Ipv4Addr,
    ports: Vec<u16>,
    timeout: Duration,
    sem: Arc<Semaphore>,
    opens: mpsc::UnboundedSender<(Ipv4Addr, u16)>,
) -> HostProbe {
    type Probed = (u16, PortState, Option<String>);
    let mut set: JoinSet<Probed> = JoinSet::new();
    let mut open = Vec::new();
    let mut answered = false;
    let mut ssh: Option<(u16, String)> = None;
    let mut take = |(port, state, banner): Probed| match state {
        PortState::Open => {
            open.push(port);
            answered = true;
            let _ = opens.send((addr, port));
            if let Some(b) = banner
                && ssh.as_ref().is_none_or(|(p, _)| *p != 22 && port == 22)
            {
                ssh = Some((port, b));
            }
        }
        PortState::Refused => answered = true,
        PortState::Silent => {}
    };
    for port in ports {
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        set.spawn(async move {
            let _permit = permit;
            let (state, banner) = probe(
                SocketAddr::from((addr, port)),
                timeout,
                banner::wants_banner(port),
            )
            .await;
            (port, state, banner)
        });
        while let Some(Ok(r)) = set.try_join_next() {
            take(r);
        }
    }
    while let Some(Ok(r)) = set.join_next().await {
        take(r);
    }
    open.sort_unstable();
    HostProbe {
        addr,
        answered,
        open,
        ssh,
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
    probe(addr, timeout, false).await.0
}

/// Tries one TCP connection. With `read_banner`, an open port is given
/// [`banner::BANNER_WAIT`] to send an SSH version line (nothing is sent to
/// it); then the connection is closed.
pub async fn probe(
    addr: SocketAddr,
    timeout: Duration,
    read_banner: bool,
) -> (PortState, Option<String>) {
    match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
        Ok(Ok(mut stream)) => {
            let banner = if read_banner {
                banner::read_ssh_banner(&mut stream, banner::BANNER_WAIT).await
            } else {
                None
            };
            (PortState::Open, banner)
        }
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => (PortState::Refused, None),
        _ => (PortState::Silent, None),
    }
}

/// Asks for the devices' names and applies each finding as it comes in,
/// reporting the changed device.
async fn look_up_names(
    devices: &mut [Device],
    plan: names::Plan,
    events: &mpsc::Sender<ScanEvent>,
) {
    let (tx, mut rx) = mpsc::channel(256);
    let index: std::collections::HashMap<Ipv4Addr, usize> = devices
        .iter()
        .enumerate()
        .map(|(i, d)| (d.addr, i))
        .collect();
    let apply = async {
        while let Some((addr, finding)) = rx.recv().await {
            if let Some(&i) = index.get(&addr)
                && names::apply(&mut devices[i], finding)
            {
                let _ = events
                    .send(ScanEvent::Updated(Box::new(devices[i].clone())))
                    .await;
            }
        }
    };
    tokio::join!(names::lookup(plan, tx), apply);
}
