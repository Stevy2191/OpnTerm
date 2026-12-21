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
#[cfg(windows)]
mod icmp_windows;
pub mod mac;
pub mod names;
pub mod neigh;
pub mod netinfo;
pub mod oui;
pub mod smb;
pub mod snmp;
mod sweep;
pub mod targets;
pub mod topology;
pub mod wol;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::mem::take;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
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

/// The ports whose answers say what a device is, ascending. The plain
/// words for each are in `opnterm_discovery::ports::USEFUL`, which a test
/// keeps equal to this list.
pub const USEFUL_PORTS: &[u16] = &[
    21, 22, 23, 25, 53, 80, 88, 135, 139, 389, 443, 445, 515, 548, 554, 631, 1433, 1521, 1883,
    2049, 3306, 3389, 5000, 5001, 5060, 5432, 5900, 5985, 6379, 7000, 8000, 8006, 8008, 8009, 8080,
    8123, 8443, 8883, 9000, 9090, 9100, 10000, 32400, 62078,
];

/// The few ports a first look at an address tries: enough to tell that a
/// device is there.
pub const FIND_PORTS: &[u16] = &[22, 23, 80, 135, 443, 445, 3389, 8080, 9100];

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
    /// Every port to try on a device that was found: the ports of
    /// `find_ports` in the first look, the rest once a device answers.
    pub ports: Vec<u16>,
    /// The few ports every address is tried on to see whether a device is
    /// there.
    pub find_ports: Vec<u16>,
    /// How long one port connection may take in the first look.
    pub find_timeout: Duration,
    /// How long one port connection may take when identifying a device.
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
    /// Use these as this computer's gateways instead of reading them from
    /// the system (`None`: read them). For tests, so none reaches the real
    /// router.
    pub routers: Option<Vec<Ipv4Addr>>,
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
            ports: USEFUL_PORTS.to_vec(),
            find_ports: FIND_PORTS.to_vec(),
            find_timeout: Duration::from_millis(500),
            connect_timeout: Duration::from_millis(800),
            ping_wait: Duration::from_millis(1500),
            concurrency: 128,
            ping_interval: Duration::from_millis(2),
            resolve_names: true,
            snmp: None,
            routers: None,
        }
    }
}

impl ScanOptions {
    /// Tries exactly `ports`, on every address: for "My own ports".
    pub fn with_ports(self, ports: Vec<u16>) -> Self {
        ScanOptions {
            find_ports: ports.clone(),
            ports,
            // Own ports wait as long for a connection as they always did.
            find_timeout: self.connect_timeout,
            ..self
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
    /// It is one of this computer's default gateways.
    pub gateway: bool,
    /// Its SNMP says it forwards traffic (`ipForwarding` is 1).
    pub forwards: bool,
    /// What its Windows file-sharing port says about it.
    pub smb: Option<smb::SmbInfo>,
    /// How long it has been running, in seconds (SNMP).
    pub uptime_s: Option<u64>,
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
            gateway: false,
            forwards: false,
            smb: None,
            uptime_s: None,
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
    /// Addresses whose first look is over (answered or not), at least every
    /// 250 ms while there are any.
    Checked(Vec<Ipv4Addr>),
    /// `done` of `total` ports tried, at most every 250 ms. Sent when the
    /// scan has a single address (every port it will try, "Check all ports"
    /// shows it), or when the first look has more ports than connections
    /// (`find_ports.len() > concurrency`: the first-look ports of all
    /// addresses), so the count moves even where an address takes long.
    Ports { done: usize, total: usize },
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
    /// [`ask_snmp`] is over; sent just before its [`ScanEvent::Finished`].
    /// `router_answered` is false when no router answered SNMP.
    ///
    /// That `Finished` is **not** a full scan's: its devices are the ones
    /// given to `ask_snmp`, with only their SNMP details changed, and
    /// nothing was pinged or port-checked. A handler for it must merge the
    /// details and leave last-seen times, the scanned-range memory and the
    /// scan's duration alone.
    Asked { router_answered: bool },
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

/// How often streamed results (checked addresses, ports tried) are sent.
const REPORT_EVERY: Duration = Duration::from_millis(250);

/// Stops its task when dropped, so a cancelled scan leaves nothing behind.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Scans `targets`, reporting through `events`. Dropping the future (or
/// aborting its task) cancels everything it started.
///
/// Two steps: every address is first tried on the few `find_ports` (and
/// pinged), a few addresses at a time; a device that answers is then tried
/// on the rest of the ports and asked for its web page, while the devices
/// found are asked for their names.
pub async fn scan(targets: Vec<Ipv4Addr>, opts: ScanOptions, events: mpsc::Sender<ScanEvent>) {
    let started = AtomicUsize::new(0);
    scan_with(
        targets,
        opts,
        events,
        |addr, timeout| probe(addr, timeout, banner::wants_banner(addr.port())),
        |addr, port| banner::fetch_http(SocketAddrV4::new(addr, port)),
        smb::ask,
        true,
        &started,
    )
    .await;
}

/// The most an [`ask_snmp`] waits for answers.
const ASK_LIMIT: Duration = Duration::from_secs(5);

/// Asks `devices` and this computer's gateways over SNMP, and nothing else:
/// no ping, no port checks. What they say (names, MAC addresses, uptime,
/// whether they route) is merged into the devices, each change sent as
/// [`ScanEvent::Updated`]; then [`ScanEvent::Asked`] and a
/// [`ScanEvent::Finished`] with the whole list, whose ports and ping are
/// as they were given. Ends when `events` is dropped, and in 5 s at most.
///
/// The closing [`ScanEvent::Finished`] is not a full scan's (see
/// [`ScanEvent::Asked`]): merge it, do not treat it as a scan that ran.
pub async fn ask_snmp(devices: Vec<Device>, community: Community, events: mpsc::Sender<ScanEvent>) {
    let gateways = tokio::task::spawn_blocking(netinfo::gateways)
        .await
        .unwrap_or_default();
    let routers: Vec<Ipv4Addr> = gateways.iter().map(|g| g.addr).collect();
    ask_snmp_at(
        devices,
        community,
        &routers,
        names::snmp::PORT,
        ASK_LIMIT,
        events,
    )
    .await;
}

/// [`ask_snmp`] with the routers, the SNMP port and the time limit given.
/// The server uses it with its own gateways (those its relay allows); tests
/// use it with an agent on loopback. Routers may only tell about the
/// addresses of `devices`.
pub async fn ask_snmp_at(
    mut devices: Vec<Device>,
    community: Community,
    routers: &[Ipv4Addr],
    port: u16,
    limit: Duration,
    events: mpsc::Sender<ScanEvent>,
) {
    let addrs: Vec<Ipv4Addr> = devices.iter().map(|d| d.addr).collect();
    // Answers are kept for the addresses the caller gave, and the routers
    // may only tell about those.
    let known: HashSet<Ipv4Addr> = addrs.iter().copied().collect();
    let (tx, mut rx) = mpsc::channel::<(Ipv4Addr, names::Finding)>(64);
    // Set as soon as a router answers, so the time limit cannot hide it.
    let router_seen = std::sync::atomic::AtomicBool::new(false);
    {
        let ask = async {
            names::snmp::lookup(
                &addrs,
                &known,
                &community.0,
                routers,
                port,
                &router_seen,
                &tx,
            )
            .await;
            drop(tx);
        };
        tokio::pin!(ask);
        let mut asking = true;
        let deadline = tokio::time::sleep(limit);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = events.closed() => return,
                () = &mut deadline => break,
                () = &mut ask, if asking => asking = false,
                found = rx.recv() => {
                    let Some((addr, finding)) = found else { break };
                    if let Some(d) = devices.iter_mut().find(|d| d.addr == addr)
                        && names::apply(d, finding)
                        && events.send(ScanEvent::Updated(Box::new(d.clone()))).await.is_err()
                    {
                        return;
                    }
                }
            }
        }
    }
    devices.sort_by_key(|d| d.addr);
    let router_answered = router_seen.load(Ordering::Relaxed);
    if events
        .send(ScanEvent::Asked { router_answered })
        .await
        .is_err()
    {
        return;
    }
    let _ = events
        .send(ScanEvent::Finished {
            devices,
            ping_available: true,
            refusals_ignored: false,
        })
        .await;
}

/// What a scan knows while it runs.
#[derive(Default)]
struct Run {
    live: HashMap<Ipv4Addr, Device>,
    /// Addresses whose first look is over.
    checked: HashSet<Ipv4Addr>,
    /// Checked since the last report.
    unreported: Vec<Ipv4Addr>,
    /// Addresses that refused and nothing else.
    refused_only: BTreeSet<Ipv4Addr>,
    done: usize,
    /// Devices to identify, in order, and every address ever queued.
    queue: VecDeque<Ipv4Addr>,
    queued: HashSet<Ipv4Addr>,
    /// This computer's default gateways, read once when the scan starts.
    gateways: HashSet<Ipv4Addr>,
}

impl Run {
    fn device(&mut self, addr: Ipv4Addr) -> &mut Device {
        let gateway = self.gateways.contains(&addr);
        self.live.entry(addr).or_insert_with(|| Device {
            gateway,
            ..Device::new(addr)
        })
    }

    fn enqueue(&mut self, addr: Ipv4Addr) {
        if self.queued.insert(addr) {
            self.queue.push_back(addr);
        }
    }

    /// A port answered; the device if that changed anything.
    fn open(&mut self, addr: Ipv4Addr, port: u16, banner: Option<String>) -> Option<Device> {
        let d = self.device(addr);
        let mut changed = false;
        if let Err(i) = d.open_ports.binary_search(&port) {
            d.open_ports.insert(i, port);
            changed = true;
        }
        // A port answered: it is more than a neighbour-table entry.
        if d.arp_only {
            d.arp_only = false;
            changed = true;
        }
        if let Some(b) = banner
            && d.ssh_port.is_none_or(|p| p != 22 && port == 22)
        {
            d.ssh_port = Some(port);
            d.ssh_banner = Some(b);
            changed = true;
        }
        changed.then(|| d.clone())
    }

    /// The first look at `addr` is over.
    fn checked(&mut self, addr: Ipv4Addr, refused: bool) {
        self.done += 1;
        self.checked.insert(addr);
        self.unreported.push(addr);
        if refused {
            self.refused_only.insert(addr);
        }
        // A device that answered ping or has a port open is identified now,
        // refusals or not.
        if self
            .live
            .get(&addr)
            .is_some_and(|d| d.ping || !d.open_ports.is_empty())
        {
            self.enqueue(addr);
        }
    }

    /// Ping replies: the devices that are new, which are queued once their
    /// first look is over.
    fn pings(&mut self, replies: &HashMap<Ipv4Addr, icmp::Reply>) -> Vec<Device> {
        let mut new: Vec<Ipv4Addr> = replies
            .keys()
            .filter(|a| !self.live.get(a).is_some_and(|d| d.ping))
            .copied()
            .collect();
        new.sort_unstable();
        let mut out = Vec::new();
        for addr in new {
            let reply = replies[&addr];
            let d = self.device(addr);
            d.ping = true;
            d.arp_only = false;
            d.rtt = Some(reply.rtt);
            d.ttl = reply.ttl;
            out.push(d.clone());
            if self.checked.contains(&addr) {
                self.enqueue(addr);
            }
        }
        out
    }
}

/// Identifies one device: the rest of its ports. Returns the web ports it
/// has open, which the scan reads in its web stage; a device's other
/// details never wait for its web page.
async fn identify<P, F>(
    addr: Ipv4Addr,
    ports: Arc<[u16]>,
    web_open: Vec<u16>,
    sem: Arc<Semaphore>,
    probe: P,
    hits: mpsc::Sender<sweep::Hit>,
) -> Identified
where
    P: Fn(SocketAddr) -> F + Sync,
    F: std::future::Future<Output = (PortState, Option<String>)> + Send + 'static,
{
    let Some(tried) = sweep::try_ports(addr, &ports, &sem, &probe, &hits).await else {
        return Identified::default();
    };
    let smb = web_open
        .iter()
        .chain(&tried.open)
        .any(|p| *p == SMB_PORT)
        .then_some(addr);
    let web = web_open
        .into_iter()
        .chain(tried.open)
        .filter(|p| banner::HTTP_PORTS.contains(p))
        .collect::<BTreeSet<u16>>()
        .into_iter()
        .map(|p| (addr, p))
        .collect();
    Identified { web, smb }
}

/// The Windows file-sharing port.
const SMB_PORT: u16 = 445;

/// What identifying one device's ports found.
#[derive(Default)]
struct Identified {
    /// Its open web ports, for the web stage.
    web: Vec<(Ipv4Addr, u16)>,
    /// Set when port 445 is open: ask Windows who it is.
    smb: Option<Ipv4Addr>,
}

/// Web pages read at once, across the whole scan.
const WEB_AT_ONCE: usize = 8;
/// Windows computers asked at once, across the whole scan.
const SMB_AT_ONCE: usize = 8;
/// Connections one Windows question opens at once.
const SMB_CONNECTIONS: u32 = 2;
/// How long after the last port check the web stage may still run.
const WEB_STAGE: Duration = Duration::from_secs(20);

type Pending<T> = Option<Pin<Box<dyn Future<Output = T> + Send>>>;

/// [`scan`] with the port check, and whether to ping, put in by the caller
/// (so tests can simulate a network), and a count of the devices that were
/// identified.
#[allow(clippy::too_many_arguments)]
async fn scan_with<P, F, W, H, S, A>(
    targets: Vec<Ipv4Addr>,
    opts: ScanOptions,
    events: mpsc::Sender<ScanEvent>,
    probe: P,
    fetch: W,
    smb_ask: S,
    use_ping: bool,
    identified: &AtomicUsize,
) where
    P: Fn(SocketAddr, Duration) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = (PortState, Option<String>)> + Send + 'static,
    W: Fn(Ipv4Addr, u16) -> H + Clone + Send + Sync + 'static,
    H: Future<Output = Option<banner::HttpInfo>> + Send + 'static,
    S: Fn(SocketAddr) -> A + Clone + Send + Sync + 'static,
    A: Future<Output = Option<smb::SmbInfo>> + Send + 'static,
{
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
    // Ping runs alongside the port checks.
    let pinged: Arc<Mutex<HashMap<Ipv4Addr, icmp::Reply>>> = Arc::default();
    let ping = use_ping.then(|| {
        AbortOnDrop(tokio::spawn(icmp::sweep(
            targets.clone(),
            opts.ping_interval,
            opts.ping_wait,
            pinged.clone(),
        )))
    });
    let ping_fut = async move {
        match ping {
            Some(mut p) => (&mut p.0).await.unwrap_or(false),
            None => false,
        }
    };
    tokio::pin!(ping_fut);
    let mut ping_over = false;
    let mut ping_available = false;

    // One limit on connections for both steps; every port counted.
    let limit = opts.concurrency.max(1);
    let sem = Arc::new(Semaphore::new(limit));
    let smb_permits = SMB_CONNECTIONS.min(u32::try_from(limit).unwrap_or(u32::MAX));
    let find_ports = dedup(&opts.find_ports);
    let in_find: HashSet<u16> = find_ports.iter().copied().collect();
    let ident_ports: Arc<[u16]> = dedup(&opts.ports)
        .into_iter()
        .filter(|p| !in_find.contains(p))
        .collect();
    let ports_total = find_ports.len() + ident_ports.len();
    // Ports tried in the first look, and in identifying.
    let find_tried = Arc::new(AtomicUsize::new(0));
    let ident_tried = Arc::new(AtomicUsize::new(0));
    let counted = |timeout: Duration, tried: &Arc<AtomicUsize>| {
        let (probe, tried) = (probe.clone(), tried.clone());
        move |addr: SocketAddr| {
            let (check, tried) = (probe(addr, timeout), tried.clone());
            async move {
                let r = check.await;
                tried.fetch_add(1, Ordering::Relaxed);
                r
            }
        }
    };

    let (hits_tx, mut hits_rx) = mpsc::channel::<sweep::Hit>(256);
    let (found_tx, mut found_rx) = mpsc::channel::<(Ipv4Addr, names::Finding)>(256);
    let find = sweep::find_shared(
        targets,
        &find_ports,
        limit,
        sem.clone(),
        counted(opts.find_timeout, &find_tried),
        hits_tx.clone(),
    );
    tokio::pin!(find);
    let mut find_over = false;

    let ident_at_once = (limit / ident_ports.len().max(1)).max(1);
    let mut idents: JoinSet<Identified> = JoinSet::new();
    // Web pages to read, read by the scan-wide web stage.
    let mut web_queue: VecDeque<(Ipv4Addr, u16)> = VecDeque::new();
    let mut web_set: JoinSet<()> = JoinSet::new();
    // Windows computers to ask, a few at a time.
    let mut smb_queue: VecDeque<Ipv4Addr> = VecDeque::new();
    let mut smb_set: JoinSet<()> = JoinSet::new();
    let mut web_deadline: Option<tokio::time::Instant> = None;
    // The system tool that lists them runs once, off the async threads.
    let gateway_addrs: Vec<Ipv4Addr> = match &opts.routers {
        Some(list) => list.clone(),
        None => tokio::task::spawn_blocking(netinfo::gateways)
            .await
            .unwrap_or_default()
            .iter()
            .map(|g| g.addr)
            .collect(),
    };
    let mut run = Run {
        gateways: gateway_addrs.iter().copied().collect(),
        ..Run::default()
    };
    let mut table: Pending<(Vec<Neighbour>, Vec<Interface>)> = None;
    let mut names_lookup: Pending<()> = None;
    let mut refusals_ignored = false;
    let mut table_over = false;
    let mut found_sent = false;

    let mut tick =
        tokio::time::interval_at(tokio::time::Instant::now() + REPORT_EVERY, REPORT_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ports_sent = 0;
    let mut progress_sent = 0;
    // The ports tried are reported for a single address (all its ports), or
    // when the first look has more ports than connections (all addresses'
    // first-look ports); otherwise addresses done say enough.
    let ports_report: Option<usize> = if total == 1 {
        Some(ports_total)
    } else if find_ports.len() > limit {
        Some(total * find_ports.len())
    } else {
        None
    };
    let ports_done = || {
        let n = find_tried.load(Ordering::Relaxed)
            + if total == 1 {
                ident_tried.load(Ordering::Relaxed)
            } else {
                0
            };
        n.min(ports_report.unwrap_or(0))
    };

    // A change to a device: new before `Found`, an update after it.
    macro_rules! changed {
        ($d:expr) => {{
            let d = Box::new($d);
            let _ = events
                .send(if found_sent {
                    ScanEvent::Updated(d)
                } else {
                    ScanEvent::Answered(d)
                })
                .await;
        }};
    }
    macro_rules! hit {
        ($h:expr) => {
            match $h {
                sweep::Hit::Open { addr, port, banner } => {
                    if let Some(d) = run.open(addr, port, banner) {
                        changed!(d);
                    }
                }
                sweep::Hit::Done { addr, refused } => {
                    run.checked(addr, refused);
                    // The rest is reported from the tick, at most every 250 ms.
                    if run.done == total {
                        let _ = events
                            .send(ScanEvent::Checked(take(&mut run.unreported)))
                            .await;
                        progress_sent = run.done;
                        let _ = events
                            .send(ScanEvent::Progress {
                                done: run.done,
                                total,
                            })
                            .await;
                    }
                }
            }
        };
    }

    loop {
        // Identify the devices that answered, a few at a time.
        while idents.len() < ident_at_once
            && let Some(addr) = run.queue.pop_front()
        {
            let web_open = run.device(addr).open_ports.clone();
            identified.fetch_add(1, Ordering::Relaxed);
            idents.spawn(identify(
                addr,
                ident_ports.clone(),
                web_open,
                sem.clone(),
                counted(opts.connect_timeout, &ident_tried),
                hits_tx.clone(),
            ));
        }
        // Web pages are read by one stage for the whole scan: a few at a
        // time, each holding a connection of the shared limit.
        while web_set.len() < WEB_AT_ONCE
            && let Some((addr, port)) = web_queue.pop_front()
        {
            let (sem, tx, fetch) = (sem.clone(), found_tx.clone(), fetch.clone());
            web_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return;
                };
                if let Some(info) = fetch(addr, port).await {
                    let _ = tx.send((addr, names::Finding::Http(info))).await;
                }
            });
        }
        // Port 445 open: ask the Windows computer who it is.
        while smb_set.len() < SMB_AT_ONCE
            && let Some(addr) = smb_queue.pop_front()
        {
            let (sem, tx, ask) = (sem.clone(), found_tx.clone(), smb_ask.clone());
            smb_set.spawn(async move {
                // The question opens two connections at once.
                let Ok(_permits) = sem.acquire_many_owned(smb_permits).await else {
                    return;
                };
                if let Some(info) = ask(SocketAddr::new(addr.into(), SMB_PORT)).await {
                    let _ = tx.send((addr, names::Finding::Smb(info))).await;
                }
            });
        }
        let ports_over = table_over && run.queue.is_empty() && idents.is_empty();
        if ports_over && web_deadline.is_none() {
            web_deadline = Some(tokio::time::Instant::now() + WEB_STAGE);
        }
        if ports_over
            && web_queue.is_empty()
            && web_set.is_empty()
            && smb_queue.is_empty()
            && smb_set.is_empty()
            && names_lookup.is_none()
        {
            break;
        }
        tokio::select! {
            Some(h) = hits_rx.recv() => hit!(h),
            () = &mut find, if !find_over => {
                find_over = true;
                // Everything it sent is in the channel already.
                while let Ok(h) = hits_rx.try_recv() {
                    hit!(h);
                }
                if !run.unreported.is_empty() {
                    let _ = events.send(ScanEvent::Checked(take(&mut run.unreported))).await;
                }
            }
            available = &mut ping_fut, if find_over && !ping_over => {
                ping_over = true;
                ping_available = available;
                let replies = take(&mut *pinged.lock().unwrap_or_else(|e| e.into_inner()));
                for d in run.pings(&replies) {
                    changed!(d);
                }
                let refusal_only = run
                    .refused_only
                    .iter()
                    .filter(|a| !replies.contains_key(a))
                    .count();
                refusals_ignored = refusals_unreliable(refusal_only, total);
                // Only now is it known whether refusals mean devices.
                if !refusals_ignored {
                    for addr in run.refused_only.clone() {
                        run.device(addr);
                        run.enqueue(addr);
                    }
                }
                // The sweep made the system ask for each address's MAC
                // (ARP), so the table has entries for the devices that
                // answered it.
                let target_set: HashSet<Ipv4Addr> = scanned.iter().copied().collect();
                let known: HashSet<Ipv4Addr> = run.live.keys().copied().collect();
                table = Some(Box::pin(async move {
                    let (table, ifaces) = tokio::task::spawn_blocking(|| {
                        oui::table();
                        (neigh::read_table(), interfaces())
                    })
                    .await
                    .unwrap_or_default();
                    // Linux may still be confirming some entries: give
                    // them a few seconds.
                    let table = neigh::settle(
                        table,
                        neigh::read_table,
                        &target_set,
                        &known,
                        Duration::from_secs(6),
                    )
                    .await;
                    (table, ifaces)
                }));
            }
            (table_read, ifaces) = async { table.as_mut().expect("polled only when set").await }, if table.is_some() => {
                table = None;
                table_over = true;
                let mut devices: Vec<Device> = run.live.values().cloned().collect();
                devices.sort_by_key(|d| d.addr);
                attach_neighbours(&mut devices, before.as_deref(), &table_read, &scanned, &ifaces);
                for d in &mut devices {
                    d.gateway = run.gateways.contains(&d.addr);
                    run.live.insert(d.addr, d.clone());
                    // Found through the neighbour table: identified too.
                    run.enqueue(d.addr);
                }
                if opts.resolve_names && !devices.is_empty() {
                    found_sent = true;
                    let _ = events.send(ScanEvent::Found { devices: devices.clone() }).await;
                    let plan = names::Plan {
                        addrs: devices.iter().map(|d| d.addr).collect(),
                        // Multicast stays on the scanned subnet's own link.
                        multicast_if: scanned
                            .first()
                            .and_then(|a| ifaces.iter().find(|i| i.network.contains(*a)))
                            .map(|i| i.addr),
                        dns: true,
                        snmp: opts.snmp.as_ref().map(|c| c.0.clone()),
                        // Each device's web pages are read as it is identified.
                        http: Vec::new(),
                        routers: Vec::new(),
                    };
                    let tx = found_tx.clone();
                    let routers = gateway_addrs.clone();
                    names_lookup = Some(Box::pin(async move {
                        let mut plan = plan;
                        // A routed subnet: this computer's gateways may
                        // know its devices' MACs (their ARP tables, over
                        // SNMP, #54).
                        if plan.snmp.is_some() && plan.multicast_if.is_none() {
                            plan.routers = routers;
                        }
                        names::lookup(plan, tx).await;
                    }));
                }
            }
            () = async { names_lookup.as_mut().expect("polled only when set").await }, if names_lookup.is_some() => {
                names_lookup = None;
            }
            Some(r) = idents.join_next(), if !idents.is_empty() => {
                if let Ok(found) = r {
                    web_queue.extend(found.web);
                    smb_queue.extend(found.smb);
                }
            }
            _ = web_set.join_next(), if !web_set.is_empty() => {}
            _ = smb_set.join_next(), if !smb_set.is_empty() => {}
            () = async { tokio::time::sleep_until(web_deadline.expect("polled only when set")).await },
                if web_deadline.is_some()
                    && !(web_queue.is_empty() && web_set.is_empty() && smb_queue.is_empty() && smb_set.is_empty()) => {
                // Too slow: what has not been read is left out.
                web_queue.clear();
                web_set = JoinSet::new();
                smb_queue.clear();
                smb_set = JoinSet::new();
            }
            Some((addr, finding)) = found_rx.recv() => {
                if let Some(d) = run.live.get_mut(&addr)
                    && names::apply(d, finding)
                {
                    let d = d.clone();
                    changed!(d);
                }
            }
            _ = tick.tick() => {
                if !run.unreported.is_empty() {
                    let _ = events.send(ScanEvent::Checked(take(&mut run.unreported))).await;
                }
                if run.done != progress_sent {
                    progress_sent = run.done;
                    let _ = events.send(ScanEvent::Progress { done: run.done, total }).await;
                }
                if let Some(of) = ports_report {
                    let n = ports_done();
                    if n != ports_sent {
                        ports_sent = n;
                        let _ = events.send(ScanEvent::Ports { done: n, total: of }).await;
                    }
                }
            }
        }
        // Ping replies that came in meanwhile.
        if !ping_over {
            let replies: HashMap<Ipv4Addr, icmp::Reply> =
                pinged.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for d in run.pings(&replies) {
                changed!(d);
            }
        }
    }
    // What the last devices sent before they ended.
    while let Ok((addr, finding)) = found_rx.try_recv() {
        if let Some(d) = run.live.get_mut(&addr)
            && names::apply(d, finding)
        {
            let d = d.clone();
            changed!(d);
        }
    }
    while let Ok(h) = hits_rx.try_recv() {
        hit!(h);
    }
    if let Some(of) = ports_report
        && ports_sent != of
    {
        let _ = events
            .send(ScanEvent::Ports {
                done: of,
                total: of,
            })
            .await;
    }
    let _ = progress_sent; // the `hit!` above is the last to set it
    let mut devices: Vec<Device> = run.live.into_values().collect();
    devices.sort_by_key(|d| d.addr);
    let _ = events
        .send(ScanEvent::Finished {
            devices,
            ping_available,
            refusals_ignored,
        })
        .await;
}

/// `ports` without repeats, in order.
fn dedup(ports: &[u16]) -> Vec<u16> {
    let mut seen = HashSet::new();
    ports.iter().copied().filter(|p| seen.insert(*p)).collect()
}
/// Whether `refusal_only` addresses (that only refused connections) out of
/// `total` look like a firewall answering for everyone rather than real
/// devices: at least 16 addresses scanned and over 90% refused.
pub fn refusals_unreliable(refusal_only: usize, total: usize) -> bool {
    total >= 16 && refusal_only * 10 > total * 9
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A firewall that refuses every address: nothing is listed and no
    /// device is identified.
    #[tokio::test]
    async fn refused_everywhere_starts_nothing() {
        let targets: Vec<Ipv4Addr> = (1..=20).map(|i| Ipv4Addr::new(127, 0, 5, i)).collect();
        let identified = AtomicUsize::new(0);
        let (tx, mut rx) = mpsc::channel(256);
        let opts = ScanOptions {
            resolve_names: false,
            ..ScanOptions::default()
        };
        scan_with(
            targets,
            opts,
            tx,
            |_, _| async { (PortState::Refused, None) },
            |_, _| async { None },
            |_| async { None },
            false,
            &identified,
        )
        .await;
        let mut last = None;
        while let Some(e) = rx.recv().await {
            last = Some(e);
        }
        let Some(ScanEvent::Finished {
            devices,
            refusals_ignored,
            ..
        }) = last
        else {
            panic!("{last:?}");
        };
        assert!(refusals_ignored);
        assert!(devices.is_empty(), "{devices:?}");
        assert_eq!(identified.load(Ordering::Relaxed), 0);
    }

    fn net(third: u8, n: u8) -> Vec<Ipv4Addr> {
        (1..=n).map(|i| Ipv4Addr::new(10, 9, third, i)).collect()
    }

    fn quiet() -> ScanOptions {
        ScanOptions {
            resolve_names: false,
            ..ScanOptions::default()
        }
    }

    /// Runs a simulated scan, with the time each event came.
    async fn timed<P, F, W, H>(
        targets: Vec<Ipv4Addr>,
        opts: ScanOptions,
        probe: P,
        fetch: W,
    ) -> Vec<(tokio::time::Instant, ScanEvent)>
    where
        P: Fn(SocketAddr, Duration) -> F + Clone + Send + Sync + 'static,
        F: Future<Output = (PortState, Option<String>)> + Send + 'static,
        W: Fn(Ipv4Addr, u16) -> H + Clone + Send + Sync + 'static,
        H: Future<Output = Option<banner::HttpInfo>> + Send + 'static,
    {
        timed_smb(targets, opts, probe, fetch, |_| async { None }).await
    }

    /// [`timed`], with the Windows question put in too.
    async fn timed_smb<P, F, W, H, S, A>(
        targets: Vec<Ipv4Addr>,
        opts: ScanOptions,
        probe: P,
        fetch: W,
        smb_ask: S,
    ) -> Vec<(tokio::time::Instant, ScanEvent)>
    where
        P: Fn(SocketAddr, Duration) -> F + Clone + Send + Sync + 'static,
        F: Future<Output = (PortState, Option<String>)> + Send + 'static,
        W: Fn(Ipv4Addr, u16) -> H + Clone + Send + Sync + 'static,
        H: Future<Output = Option<banner::HttpInfo>> + Send + 'static,
        S: Fn(SocketAddr) -> A + Clone + Send + Sync + 'static,
        A: Future<Output = Option<smb::SmbInfo>> + Send + 'static,
    {
        let identified = AtomicUsize::new(0);
        let (tx, mut rx) = mpsc::channel(4096);
        let run = scan_with(targets, opts, tx, probe, fetch, smb_ask, false, &identified);
        let drain = async {
            let mut out = Vec::new();
            while let Some(e) = rx.recv().await {
                out.push((tokio::time::Instant::now(), e));
            }
            out
        };
        tokio::join!(run, drain).1
    }

    /// The longest time the counter (addresses checked, or ports tried)
    /// sat still from the start to the end of the first look.
    fn longest_still(
        events: &[(tokio::time::Instant, ScanEvent)],
        start: tokio::time::Instant,
    ) -> Duration {
        let (mut last, mut gap) = (start, Duration::ZERO);
        let (mut done_seen, mut ports_seen) = (usize::MAX, usize::MAX);
        for (at, e) in events {
            let moved = match e {
                ScanEvent::Progress { done, .. } if *done != done_seen => {
                    done_seen = *done;
                    true
                }
                ScanEvent::Ports { done, .. } if *done != ports_seen => {
                    ports_seen = *done;
                    true
                }
                _ => false,
            };
            if moved {
                gap = gap.max(*at - last);
                last = *at;
            }
            if matches!(e, ScanEvent::Progress { done, total } if done == total) {
                break;
            }
        }
        gap
    }

    async fn silent(_: SocketAddr, t: Duration) -> (PortState, Option<String>) {
        tokio::time::sleep(t).await;
        (PortState::Silent, None)
    }

    /// A scan that is stopped while it pings leaves no task behind: the
    /// ICMP receive loop ends with it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_scan_leaves_no_task_running() {
        let handle = tokio::runtime::Handle::current();
        let before = handle.metrics().num_alive_tasks();
        for _ in 0..3 {
            let (tx, _rx) = mpsc::channel(4096);
            let opts = quiet().with_ports(vec![1]);
            let task = tokio::spawn(scan(vec![Ipv4Addr::LOCALHOST], opts, tx));
            tokio::time::sleep(Duration::from_millis(300)).await;
            task.abort();
            let _ = task.await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(handle.metrics().num_alive_tasks(), before);
    }

    /// A device that answers ping and refuses the first-look ports is
    /// identified at once, whichever of the two is learned first.
    #[test]
    fn a_pinged_device_that_refuses_is_queued() {
        let a = Ipv4Addr::new(10, 9, 0, 1);
        let reply = icmp::Reply {
            rtt: Duration::from_millis(1),
            ttl: Some(64),
        };
        let replies = HashMap::from([(a, reply)]);
        let mut run = Run::default();
        run.pings(&replies);
        run.checked(a, true);
        assert_eq!(run.queue, VecDeque::from([a]));
        let mut run = Run::default();
        run.checked(a, true);
        assert!(run.queue.is_empty());
        run.pings(&replies);
        assert_eq!(run.queue, VecDeque::from([a]));
    }

    /// The same, in a scan: the ping is seen while the first look still
    /// runs, and the rest of the ports are tried before it is over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pinged_device_that_refuses_is_identified_before_the_find_step_ends() {
        if !matches!(
            icmp::ping_once(Ipv4Addr::LOCALHOST, 1, Duration::from_millis(500)).await,
            Ok(Some(_))
        ) {
            eprintln!("skipped: no ping on this machine");
            return;
        }
        let targets: Vec<Ipv4Addr> = (1..=60).map(|i| Ipv4Addr::new(127, 0, 0, i)).collect();
        let start = std::time::Instant::now();
        let first_other = Arc::new(Mutex::new(None));
        let seen = first_other.clone();
        let identified = AtomicUsize::new(0);
        let (tx, mut rx) = mpsc::channel(4096);
        let opts = ScanOptions {
            find_ports: vec![80],
            ports: vec![80, 81],
            ..quiet()
        };
        let probe = move |a: SocketAddr, t: Duration| {
            let seen = seen.clone();
            async move {
                if a.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST) {
                    // It refuses only after its ping reply is in.
                    if a.port() == 80 {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    if a.port() == 81 {
                        seen.lock().unwrap().get_or_insert(start.elapsed());
                    }
                    return (PortState::Refused, None);
                }
                tokio::time::sleep(t.max(Duration::from_secs(3))).await;
                (PortState::Silent, None)
            }
        };
        let run = scan_with(
            targets,
            opts,
            tx,
            probe,
            |_, _| async { None },
            |_| async { None },
            true,
            &identified,
        );
        let drain = async {
            let mut find_end = None;
            while let Some(e) = rx.recv().await {
                if matches!(e, ScanEvent::Progress { done, total } if done == total) {
                    find_end = Some(start.elapsed());
                }
            }
            find_end
        };
        let ((), find_end) = tokio::join!(run, drain);
        let (first, find_end) = (first_other.lock().unwrap().unwrap(), find_end.unwrap());
        assert!(
            first + Duration::from_secs(1) < find_end,
            "identified at {first:?}, first look over at {find_end:?}"
        );
    }

    /// A device found only by ARP, then found to have a port open, is no
    /// longer "ARP only".
    #[test]
    fn an_open_port_clears_arp_only() {
        let a = Ipv4Addr::new(10, 9, 0, 1);
        let mut run = Run::default();
        run.device(a).arp_only = true;
        assert!(run.open(a, 62078, None).is_some());
        assert!(!run.live[&a].arp_only);
        let mut run = Run::default();
        run.device(a).arp_only = true;
        let reply = icmp::Reply {
            rtt: Duration::from_millis(1),
            ttl: None,
        };
        run.pings(&HashMap::from([(a, reply)]));
        assert!(!run.live[&a].arp_only);
    }

    /// Many web servers that accept and never answer do not hold up the
    /// scan: web reads are one stage that ends 20 s after the last port
    /// check.
    #[tokio::test(start_paused = true)]
    async fn many_silent_web_servers_do_not_hold_up_the_scan() {
        let last_check = Arc::new(Mutex::new(tokio::time::Instant::now()));
        let seen = last_check.clone();
        let web = move |a: SocketAddr, t: Duration| {
            let seen = seen.clone();
            async move {
                let r = if a.port() == 80 {
                    PortState::Open
                } else {
                    tokio::time::sleep(t).await;
                    PortState::Silent
                };
                *seen.lock().unwrap() = tokio::time::Instant::now();
                (r, None)
            }
        };
        let stuck = |_: Ipv4Addr, _: u16| std::future::pending::<Option<banner::HttpInfo>>();
        let events = timed(net(1, 40), quiet(), web, stuck).await;
        let end = events.last().unwrap().0;
        let after = end - *last_check.lock().unwrap();
        assert!(after <= Duration::from_secs(21), "{after:?}");
        let Some((_, ScanEvent::Finished { devices, .. })) = events.last() else {
            panic!()
        };
        assert_eq!(devices.len(), 40);
        assert!(devices.iter().all(|d| d.open_ports == vec![80]));
    }

    /// A pretend network: `open(addr)` lists the ports each device has open.
    fn open_on(
        open: fn(Ipv4Addr) -> &'static [u16],
    ) -> impl Fn(SocketAddr, Duration) -> std::future::Ready<(PortState, Option<String>)>
    + Clone
    + Send
    + Sync
    + 'static {
        move |a, _| {
            let IpAddr::V4(ip) = a.ip() else {
                unreachable!()
            };
            let state = if open(ip).contains(&a.port()) {
                PortState::Open
            } else {
                PortState::Silent
            };
            std::future::ready((state, None))
        }
    }

    /// Port 445 found in the first look on one device and in identifying
    /// on another: both are asked, and what they say reaches the list.
    #[tokio::test(start_paused = true)]
    async fn windows_computers_are_asked_whichever_step_finds_port_445() {
        let asked: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
        let log = asked.clone();
        let ask = move |a: SocketAddr| {
            log.lock().unwrap().push(a);
            let name = format!("PC-{}", a.ip());
            async move {
                Some(smb::SmbInfo {
                    computer: Some(name),
                    ..smb::SmbInfo::default()
                })
            }
        };
        // 445 is a first-look port: every device with it open is found by
        // it. Nothing else is open, so the other ports are never tried.
        let opts = ScanOptions {
            find_ports: vec![445],
            ports: vec![445, 80],
            ..quiet()
        };
        let probe = open_on(|ip| if ip.octets()[3] <= 2 { &[445] } else { &[] });
        let events = timed_smb(net(6, 3), opts, probe, |_, _| async { None }, ask.clone()).await;
        let Some((_, ScanEvent::Finished { devices, .. })) = events.last() else {
            panic!("{:?}", events.last())
        };
        assert_eq!(devices.len(), 2, "{devices:?}");
        for d in devices {
            let want = format!("PC-{}", d.addr);
            assert_eq!(
                d.smb.as_ref().and_then(|s| s.computer.as_deref()),
                Some(want.as_str()),
                "{d:?}"
            );
        }
        let mut got: Vec<SocketAddr> = asked.lock().unwrap().drain(..).collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                SocketAddr::from(([10, 9, 6, 1], 445)),
                SocketAddr::from(([10, 9, 6, 2], 445))
            ]
        );

        // 445 is not a first-look port: found by the web port first, then
        // in identifying.
        let opts = ScanOptions {
            find_ports: vec![80],
            ports: vec![80, 445],
            ..quiet()
        };
        let probe = open_on(|ip| match ip.octets()[3] {
            1 => &[80, 445],
            2 => &[80],
            _ => &[],
        });
        let events = timed_smb(net(7, 3), opts, probe, |_, _| async { None }, ask).await;
        let Some((_, ScanEvent::Finished { devices, .. })) = events.last() else {
            panic!("{:?}", events.last())
        };
        assert_eq!(devices.len(), 2, "{devices:?}");
        let with: Vec<Ipv4Addr> = devices
            .iter()
            .filter(|d| d.smb.is_some())
            .map(|d| d.addr)
            .collect();
        assert_eq!(with, vec![Ipv4Addr::new(10, 9, 7, 1)]);
        assert_eq!(
            asked.lock().unwrap().as_slice(),
            [SocketAddr::from(([10, 9, 7, 1], 445))]
        );
        // The findings were sent as device changes, not only at the end.
        assert!(events.iter().any(|(_, e)| matches!(
            e,
            ScanEvent::Updated(d) | ScanEvent::Answered(d) if d.smb.is_some()
        )));
    }

    /// A Windows computer that never answers does not hold up the scan:
    /// the stage ends 20 s after the last port check.
    #[tokio::test(start_paused = true)]
    async fn a_windows_computer_that_never_answers_does_not_hold_up_the_scan() {
        let last_check = Arc::new(Mutex::new(tokio::time::Instant::now()));
        let seen = last_check.clone();
        let probe = move |a: SocketAddr, t: Duration| {
            let seen = seen.clone();
            async move {
                let r = if a.port() == 445 {
                    PortState::Open
                } else {
                    tokio::time::sleep(t).await;
                    PortState::Silent
                };
                *seen.lock().unwrap() = tokio::time::Instant::now();
                (r, None)
            }
        };
        let opts = ScanOptions {
            find_ports: vec![445],
            ports: vec![445, 80],
            ..quiet()
        };
        let stuck = |_: SocketAddr| std::future::pending::<Option<smb::SmbInfo>>();
        let events = timed_smb(net(8, 20), opts, probe, |_, _| async { None }, stuck).await;
        let end = events.last().unwrap().0;
        let after = end - *last_check.lock().unwrap();
        assert!(after <= Duration::from_secs(21), "{after:?}");
        let Some((_, ScanEvent::Finished { devices, .. })) = events.last() else {
            panic!()
        };
        assert_eq!(devices.len(), 20);
        assert!(devices.iter().all(|d| d.smb.is_none()));
    }

    /// Windows questions stay within 8 at once, and each holds two of the
    /// scan's connections.
    #[tokio::test(start_paused = true)]
    async fn windows_questions_are_limited_and_count_both_connections() {
        let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let finished = Arc::new(AtomicUsize::new(0));
        let (n, m, f) = (now.clone(), most.clone(), finished.clone());
        let ask = move |_: SocketAddr| {
            let (n, m, f) = (n.clone(), m.clone(), f.clone());
            async move {
                m.fetch_max(n.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(1)).await;
                n.fetch_sub(1, Ordering::SeqCst);
                f.fetch_add(1, Ordering::SeqCst);
                None
            }
        };
        let opts = ScanOptions {
            find_ports: vec![445],
            ports: vec![445],
            concurrency: 6,
            ..quiet()
        };
        timed_smb(
            net(9, 30),
            opts,
            open_on(|_| &[445]),
            |_, _| async { None },
            ask,
        )
        .await;
        // Six connections, two a question: three at a time.
        assert_eq!(most.load(Ordering::SeqCst), 3, "{most:?}");
        // The scan waited for every question.
        assert_eq!(finished.load(Ordering::SeqCst), 30);
    }

    /// Port checks and web reads together never use more connections than
    /// `concurrency`, and web reads stay within 8 at once.
    #[tokio::test(start_paused = true)]
    async fn connections_never_exceed_concurrency_web_reads_included() {
        let now = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let web_now = Arc::new(AtomicUsize::new(0));
        let web_most = Arc::new(AtomicUsize::new(0));
        let (n, m) = (now.clone(), most.clone());
        let probe = move |a: SocketAddr, t: Duration| {
            let (n, m) = (n.clone(), m.clone());
            async move {
                m.fetch_max(n.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let r = if a.port() == 80 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    PortState::Open
                } else {
                    tokio::time::sleep(t).await;
                    PortState::Silent
                };
                n.fetch_sub(1, Ordering::SeqCst);
                (r, None)
            }
        };
        let (n, m, wn, wm) = (now.clone(), most.clone(), web_now.clone(), web_most.clone());
        let fetch = move |_: Ipv4Addr, _: u16| {
            let (n, m, wn, wm) = (n.clone(), m.clone(), wn.clone(), wm.clone());
            async move {
                m.fetch_max(n.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                wm.fetch_max(wn.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(2500)).await;
                n.fetch_sub(1, Ordering::SeqCst);
                wn.fetch_sub(1, Ordering::SeqCst);
                None
            }
        };
        let opts = ScanOptions {
            concurrency: 16,
            ..quiet()
        };
        timed(net(2, 30), opts, probe, fetch).await;
        assert!(most.load(Ordering::SeqCst) <= 16, "{most:?}");
        assert!(most.load(Ordering::SeqCst) > 8, "the limit was not reached");
        assert!(web_most.load(Ordering::SeqCst) <= 8, "{web_most:?}");
        assert!(
            web_most.load(Ordering::SeqCst) > 1,
            "web reads ran one by one"
        );
    }

    /// The counter moves at least every second, at low concurrency and
    /// with a long own list.
    #[tokio::test(start_paused = true)]
    async fn the_counter_moves_at_least_every_second() {
        let start = tokio::time::Instant::now();
        let opts = ScanOptions {
            concurrency: 16,
            ..quiet()
        };
        let events = timed(net(3, 64), opts, silent, |_, _| async { None }).await;
        let gap = longest_still(&events, start);
        assert!(gap <= Duration::from_secs(1), "concurrency 16: {gap:?}");

        let start = tokio::time::Instant::now();
        let own: Vec<u16> = (1000..1100).collect();
        let events = timed(net(4, 64), quiet().with_ports(own), silent, |_, _| async {
            None
        })
        .await;
        let gap = longest_still(&events, start);
        assert!(gap <= Duration::from_secs(1), "100 own ports: {gap:?}");
    }

    /// A first look with more ports than connections reports the ports
    /// tried, out of addresses x first-look ports.
    #[tokio::test(start_paused = true)]
    async fn a_long_first_look_reports_the_ports_tried() {
        let start = tokio::time::Instant::now();
        let own: Vec<u16> = (1000..1100).collect();
        let opts = ScanOptions {
            concurrency: 16,
            ..quiet().with_ports(own)
        };
        let events = timed(net(5, 6), opts, silent, |_, _| async { None }).await;
        let ports: Vec<(usize, usize)> = events
            .iter()
            .filter_map(|(_, e)| match e {
                ScanEvent::Ports { done, total } => Some((*done, *total)),
                _ => None,
            })
            .collect();
        assert!(ports.len() > 4, "{ports:?}");
        assert!(ports.iter().all(|(_, t)| *t == 600), "{ports:?}");
        assert!(ports.windows(2).all(|w| w[0].0 <= w[1].0));
        let gap = longest_still(&events, start);
        assert!(gap <= Duration::from_secs(1), "{gap:?}");
    }

    /// An address that said nothing in the first look is never tried on
    /// the other ports; one that answered is, and only afterwards.
    #[tokio::test(start_paused = true)]
    async fn a_silent_address_is_never_tried_on_the_other_ports() {
        let (a, b) = (Ipv4Addr::new(10, 9, 6, 1), Ipv4Addr::new(10, 9, 6, 2));
        let log: Arc<Mutex<Vec<(Ipv4Addr, u16)>>> = Arc::default();
        let seen = log.clone();
        let probe = move |s: SocketAddr, t: Duration| {
            let seen = seen.clone();
            async move {
                let IpAddr::V4(ip) = s.ip() else {
                    unreachable!()
                };
                seen.lock().unwrap().push((ip, s.port()));
                if ip == a && s.port() == 80 {
                    return (PortState::Open, None);
                }
                tokio::time::sleep(t).await;
                (PortState::Silent, None)
            }
        };
        let opts = ScanOptions {
            find_ports: vec![80, 81],
            ports: vec![80, 81, 82, 83],
            ..quiet()
        };
        timed(vec![a, b], opts, probe, |_, _| async { None }).await;
        let log = log.lock().unwrap();
        assert!(
            log.iter().filter(|(ip, _)| *ip == b).all(|(_, p)| *p <= 81),
            "{log:?}"
        );
        let at = |ip, port| log.iter().position(|e| *e == (ip, port));
        assert!(at(a, 82).is_some() && at(a, 83).is_some(), "{log:?}");
        assert!(at(a, 82) > at(a, 81), "{log:?}");
    }

    /// Own ports wait as long as they always did.
    #[test]
    fn own_ports_keep_the_connect_timeout() {
        let o = ScanOptions::default().with_ports(vec![22]);
        assert_eq!(o.find_timeout, o.connect_timeout);
        assert_eq!(o.find_timeout, Duration::from_millis(800));
    }
}
