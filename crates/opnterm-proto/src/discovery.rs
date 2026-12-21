// SPDX-License-Identifier: GPL-3.0-or-later
//! Network discovery on the server: scans the server runs on its own
//! network, the inventory it keeps of what they found, scheduled scans,
//! the admin's log, and the topology of managed switches.
//!
//! Who may scan: admins, and members an admin allowed (`Allow discovery`);
//! never a disabled account, and nobody when the server's `.env` has
//! `OPNTERM_DISCOVERY=false` or an admin turned Network discovery off.
//! Each network belongs to the person whose scan first found it; members
//! see their own, admins everyone's, and with Shared inventory on everyone
//! allowed to scan sees (and adds to) one inventory.
//!
//! What may be scanned is limited by the relay's rules, so discovery never
//! reaches an address the relay may not. Times are Unix milliseconds
//! (`_ms`), as the app's inventory keeps them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How the server's container is connected (`OPNTERM_DISCOVERY_NETWORK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    /// Docker's bridge network (the default): the server reaches the LAN
    /// through NAT, so scans find addresses, ports and some names, but no
    /// MAC addresses, manufacturers or Bonjour names.
    #[default]
    Bridge,
    /// Host networking: the server sees the machine's networks directly.
    Host,
}

/// What a person sees of discovery on this server (`GET /v1/discovery`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// This account may scan.
    pub allowed: bool,
    /// Why not, when not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
    pub network: NetworkMode,
    /// The passive ARP and DHCP capture is running.
    pub capture: bool,
    /// The passive Bonjour listener is running.
    pub listening: bool,
    /// The most addresses one scan may cover.
    pub max_addresses: u32,
    /// The server's own networks, to offer as scan targets.
    pub interfaces: Vec<Interface>,
    pub shared_inventory: bool,
    pub scheduled_scans: bool,
    /// Scans running now that this account can see.
    pub running: Vec<ScanInfo>,
}

/// One of the server's network interfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interface {
    /// `eth0`.
    pub name: String,
    /// `192.168.1.0/24`.
    pub subnet: String,
    /// Scans of it are allowed by the relay's rules (a container's own
    /// Docker network is not).
    pub allowed: bool,
}

/// `POST /v1/discovery/scans`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanRequest {
    /// Subnets, ranges and addresses, as typed in the app
    /// (`192.168.1.0/24, 10.0.0.5-10.0.0.20`).
    pub targets: String,
    /// The ports to try (`22, 80, 8000-8100`); `None` for the default set.
    /// More than 1024 ports (`1-65535`) is an All ports scan, which the
    /// server accepts for at most 16 addresses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<String>,
    /// Ask SNMP devices for their names with this community string. Used
    /// for this scan only, never stored or logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snmp_community: Option<String>,
}

/// The answer to a started scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanStarted {
    pub id: Uuid,
    /// Addresses it covers.
    pub total: u32,
    /// Addresses left out because the relay's rules do not allow them.
    pub left_out: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanState {
    Running,
    Finished,
    Stopped,
    Failed,
}

/// A scan, running or recent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanInfo {
    pub id: Uuid,
    pub targets: String,
    pub state: ScanState,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    pub done: u32,
    pub total: u32,
    pub found: u32,
    /// Run by a schedule.
    #[serde(default)]
    pub scheduled: bool,
    /// Who ran it (in an admin's list, and with Shared inventory on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The scan's own account.
    #[serde(default)]
    pub mine: bool,
    /// The server is on the network that was scanned (it can read its
    /// neighbour table, so MAC addresses are known).
    #[serde(default)]
    pub attached: bool,
}

/// `GET /v1/discovery/scans`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanList {
    pub scans: Vec<ScanInfo>,
}

/// `GET /v1/discovery/scans/{id}?after=N`: what happened since event `N`,
/// so the page follows a scan as the app does (ask again with `next`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanEvents {
    pub info: ScanInfo,
    /// Ask with `after=next` for what comes after.
    pub next: u64,
    /// Devices found or changed since `after`, newest state of each.
    pub devices: Vec<Device>,
    /// Once the scan is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ScanResult>,
    /// Every address checked so far, as ranges (`10.0.0.1-20, 10.0.0.30`);
    /// empty until the first check.
    #[serde(default)]
    pub checked: String,
}

/// `POST /v1/discovery/scans/{id}/snmp`: ask the finished scan's devices
/// and the router again, over SNMP. The answer is `Empty`; the scan goes
/// back to running until the questions are done. The community string is
/// used for this once, never stored or logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnmpRequest {
    pub snmp_community: String,
}

impl std::fmt::Debug for SnmpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SnmpRequest { snmp_community: \u{2026} }")
    }
}

/// How a finished scan went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResult {
    /// Ping worked (otherwise only ports were tried).
    pub ping_available: bool,
    /// Nearly every address refused connections, as a firewall in the way
    /// does: refusals were not counted as devices.
    pub refusals_ignored: bool,
    /// "3 new, 1 gone", per network, or why nothing was remembered.
    pub summary: Vec<String>,
    /// The networks it was remembered in.
    pub networks: Vec<i64>,
    /// Remembered devices it covered and did not find.
    pub gone: Vec<Device>,
    /// What went wrong, for a failed scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// After asking the router over SNMP: whether a router answered.
    /// `None` when no router was asked (none the server may reach) or the
    /// ask was stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_answered: Option<bool>,
}

/// What a device's web server on one port says.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WebPage {
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm: Option<String>,
}

/// How a device compares with what the inventory remembered.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "changes")]
pub enum DeviceStatus {
    /// Seen before, nothing changed (or not compared yet).
    #[default]
    Known,
    /// Never seen on its network.
    New,
    /// Seen before, with these changes ("New address (was 10.0.0.4)").
    Changed(Vec<String>),
    /// Remembered, and not found by the last scan that covered it.
    Gone,
}

/// A device, as a scan found it or the inventory remembers it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    /// Its key in its network's inventory, once remembered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The network it is remembered in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<i64>,
    pub addr: String,
    /// The best name found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Every name found: (source, name), such as ("Bonjour", "Office printer").
    pub names: Vec<(String, String)>,
    /// Its host names (reverse DNS, `nas.local`), to match saved hosts.
    pub host_names: Vec<String>,
    /// Bonjour service types it advertises (`_ipp._tcp`).
    pub services: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workgroup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sys_descr: Option<String>,
    /// The model it announces over Bonjour (`MacBookPro18,3`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    /// The OS version it announces over Bonjour (`15.1`, #55).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    pub ping: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_us: Option<u64>,
    pub open_ports: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    /// Where `mac` came from, in words ("from the router's ARP table",
    /// #54); none for this computer's neighbour table and older servers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    /// Found only in the neighbour table (it answered ARP, nothing else).
    pub arp_only: bool,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    /// It answered the last scan that covered it.
    pub answering: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_banner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<u16>,
    pub web: Vec<WebPage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u8>,
    /// The OS its file sharing names (`Samba`, `Windows 11 (22631)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smb_os: Option<String>,
    /// Its Windows domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Whether the old SMB1 file sharing is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smb1: Option<bool>,
    /// Its clock minus the scanner's, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_skew_ms: Option<i64>,
    /// How long it has been running, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uptime_s: Option<u64>,
    /// It is one of the scanner's default gateways.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gateway: bool,
    /// Its SNMP says it forwards traffic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forwards: bool,
    /// Its type (`router`, `printer`; `unknown`), the user's when set.
    pub kind: String,
    /// "Router", "Printer".
    pub kind_label: String,
    /// "Linux", "Cisco IOS 15.2".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// How sure the guess is, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    /// Why it was guessed so.
    pub why: String,
    /// The user's own name, type and notes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_notes: Option<String>,
    #[serde(flatten)]
    pub status: DeviceStatus,
    /// Heard passively between scans: "Bonjour", "ARP" or "DHCP".
    pub heard: Vec<String>,
    /// What a DHCP request said: the client's hostname and vendor class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dhcp_hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dhcp_vendor: Option<String>,
    /// Its history on its network (in the inventory, not in a scan's
    /// events): every address it had, newest first, when it had more
    /// than one; other names it had, newest first; and every type it was
    /// guessed to be (`router`), newest first, when more than one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_names: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kinds_seen: Vec<String>,
}

/// A remembered network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    pub id: i64,
    /// `192.168.1.0/24`.
    pub subnet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_mac: Option<String>,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    pub devices: u32,
    /// Whose scan found it (in an admin's list, and with Shared inventory
    /// on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub mine: bool,
}

/// `GET /v1/discovery/networks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkList {
    pub networks: Vec<Network>,
}

/// `GET /v1/discovery/networks/{id}`: the network and its devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkDevices {
    pub network: Network,
    pub devices: Vec<Device>,
}

/// `PUT /v1/discovery/networks/{id}`: its name (`None` clears it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkEdit {
    #[serde(default)]
    pub name: Option<String>,
}

/// `PUT /v1/discovery/networks/{id}/devices/{key}`: the user's own name,
/// type (a type key such as `printer`) and notes; `None` clears each.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeviceEdit {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// A scheduled scan (with Scheduled scans on).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: Uuid,
    pub targets: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<String>,
    /// From [`MIN_EVERY_MINUTES`] to [`MAX_EVERY_MINUTES`].
    pub every_minutes: u32,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub mine: bool,
}

/// The shortest and longest time between scheduled scans.
pub const MIN_EVERY_MINUTES: u32 = 15;
pub const MAX_EVERY_MINUTES: u32 = 24 * 60;

/// `POST /v1/discovery/schedules`, `PUT /v1/discovery/schedules/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRequest {
    pub targets: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<String>,
    pub every_minutes: u32,
    pub enabled: bool,
}

/// `GET /v1/discovery/schedules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleList {
    pub schedules: Vec<Schedule>,
}

/// The admin settings of discovery (part of [`crate::AdminSettings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Network discovery (on by default; `OPNTERM_DISCOVERY=false` in the
    /// server's `.env` turns it off whatever this says).
    pub enabled: bool,
    /// Everyone allowed to scan sees one inventory (off by default).
    pub shared_inventory: bool,
    /// Scans can be scheduled (off by default; off stops every schedule).
    pub scheduled_scans: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            shared_inventory: false,
            scheduled_scans: false,
        }
    }
}

/// One line of the admin's discovery log: who scanned which range, when,
/// and how many devices were found (never names or banners).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub email: String,
    pub targets: String,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    pub found: u32,
    pub outcome: String,
    pub scheduled: bool,
}

/// `GET /v1/admin/discovery/log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogResponse {
    pub entries: Vec<LogEntry>,
}

/// The SNMP version a switch is polled with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpVersion {
    /// A community string.
    #[default]
    V2c,
    /// A user, SHA authentication and AES privacy.
    V3,
}

/// The SNMP port, when a switch's is not given.
pub const SNMP_PORT: u16 = 161;

/// A managed switch the server polls over SNMP for the topology: its
/// LLDP and CDP neighbours and its forwarding table. Only admins add,
/// change or remove switches; its secrets (the community, the SNMPv3
/// passwords) are kept sealed on the server and never sent back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    pub id: Uuid,
    /// The admin's name for it.
    pub name: String,
    /// Its IP address.
    pub address: String,
    pub port: u16,
    pub version: SnmpVersion,
    /// SNMPv3: the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v3_user: Option<String>,
    /// SNMPv3: `sha` or `sha256`; none for no authentication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    /// SNMPv3: `aes`; none for no privacy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<String>,
    /// When it was last polled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_poll_ms: Option<i64>,
    /// Why the last poll failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What the switch calls itself (`sysName`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sys_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sys_descr: Option<String>,
}

/// `POST /v1/discovery/switches`, `PUT /v1/discovery/switches/{id}`
/// (admins). On a change, a secret left empty keeps the saved one.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SwitchRequest {
    pub name: String,
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub version: SnmpVersion,
    /// v2c.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v3_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_password: Option<String>,
}

/// `GET /v1/discovery/switches`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchList {
    pub switches: Vec<Switch>,
}

/// `GET /v1/discovery/topology`: the switches, how they are linked, and
/// what is on each port.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Topology {
    pub switches: Vec<TopologySwitch>,
    /// Links between two of the switches.
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologySwitch {
    pub id: Uuid,
    /// Its `sysName`, else the admin's name for it.
    pub name: String,
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_poll_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Ports with a neighbour or a device, in the switch's order.
    pub ports: Vec<TopologyPort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyPort {
    /// Its ifIndex.
    pub index: u32,
    pub name: String,
    /// It leads to another switch or a router.
    pub uplink: bool,
    pub neighbours: Vec<TopologyNeighbour>,
    /// What is plugged into it (on a port that is not an uplink): devices
    /// of the inventory this account sees, and for admins the other
    /// addresses too.
    pub devices: Vec<PortDevice>,
    /// Addresses on it this account does not see in its inventory.
    #[serde(default)]
    pub hidden: u32,
}

/// A device on the other end of a port that told the switch about itself
/// (LLDP or CDP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyNeighbour {
    /// `LLDP` or `CDP`.
    pub protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its own port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `switch`, `router`, `access_point`, `phone`, `host` or `other`.
    pub kind: String,
    /// It is one of the switches polled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<Uuid>,
}

/// A device plugged into a port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortDevice {
    pub mac: String,
    /// The inventory's name for it (the person's own first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    /// Its type ([`Device::kind`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// Two switches linked: `a`'s port `a_port` to `b`'s `b_port`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub a: Uuid,
    pub a_port: String,
    pub b: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b_port: Option<String>,
}
