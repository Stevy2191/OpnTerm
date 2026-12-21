// SPDX-License-Identifier: GPL-3.0-or-later
//! Which network this computer is on, so the Discovery tab can remember
//! it: the default gateway of each interface, the gateway's MAC address
//! (from the neighbour table) and, where the system tells it without admin
//! rights, the Wi-Fi network's name.
//!
//! - **Gateways:** Linux reads `/proc/net/route`; macOS runs
//!   `netstat -rn -f inet`.
//! - **Wi-Fi name:** Linux asks `iwgetid`, else NetworkManager (`nmcli`).
//!   macOS gives it only to apps with Location Services permission (and
//!   redacts it in the command-line tools), so none is read there.
//!
//! Nothing here needs admin rights; the parsers are plain functions over
//! text, tested with recorded output on every system.

use std::net::{IpAddr, Ipv4Addr};

use crate::mac::MacAddr;
use crate::names::clean_text;
use crate::neigh::Neighbour;
use crate::targets::Network;
use crate::{Interface, interfaces};

/// The longest Wi-Fi name (an SSID is at most 32 bytes).
pub const MAX_WIFI_CHARS: usize = 32;

/// A default route: the gateway an interface sends other networks' traffic
/// to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    /// The interface (`en0`, `eth0`).
    pub interface: String,
    pub addr: Ipv4Addr,
}

/// The default routes in Linux's `/proc/net/route`: destination and mask
/// 0, the gateway flag set, the gateway in hex as the kernel stores it.
/// The lowest metric comes first, as the kernel prefers it.
pub fn parse_proc_net_route(text: &str) -> Vec<Gateway> {
    const RTF_UP: u32 = 0x1;
    const RTF_GATEWAY: u32 = 0x2;
    let mut routes: Vec<(u32, &str, Ipv4Addr)> = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 8 {
            continue;
        }
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        let (Some(dst), Some(gw), Some(flags), Some(mask)) =
            (hex(f[1]), hex(f[2]), hex(f[3]), hex(f[7]))
        else {
            continue;
        };
        if dst != 0 || mask != 0 || flags & (RTF_UP | RTF_GATEWAY) != RTF_UP | RTF_GATEWAY {
            continue;
        }
        // The address is printed as the in-memory (network order) value
        // read as a host-order number.
        let addr = Ipv4Addr::from(gw.to_ne_bytes());
        if addr.is_unspecified() {
            continue;
        }
        let metric = f[6].parse().unwrap_or(u32::MAX);
        routes.push((metric, f[0], addr));
    }
    // Stable: equal metrics keep the file's order.
    routes.sort_by_key(|r| r.0);
    let mut out = Vec::new();
    for (_, iface, addr) in routes {
        push(&mut out, iface, addr);
    }
    out
}

/// The default routes in macOS's `netstat -rn -f inet`: rows whose
/// destination is `default` and whose gateway is an address (not
/// `link#17`), with the interface from the `Netif` column.
pub fn parse_netstat_rn(text: &str) -> Vec<Gateway> {
    let mut netif = 3;
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.first() == Some(&"Destination") {
            if let Some(i) = f.iter().position(|c| *c == "Netif") {
                netif = i;
            }
            continue;
        }
        if f.first() != Some(&"default") {
            continue;
        }
        let (Some(addr), Some(iface)) = (
            f.get(1).and_then(|g| g.parse::<Ipv4Addr>().ok()),
            f.get(netif),
        ) else {
            continue;
        };
        if !addr.is_unspecified() {
            push(&mut out, iface, addr);
        }
    }
    out
}

fn push(out: &mut Vec<Gateway>, iface: &str, addr: Ipv4Addr) {
    let iface: String = iface.chars().take(32).collect();
    if !out.iter().any(|g| g.interface == iface) {
        out.push(Gateway {
            interface: iface,
            addr,
        });
    }
}

/// This computer's default gateways, one per interface (the first route
/// of each). Empty when the system tells none.
pub fn gateways() -> Vec<Gateway> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        std::fs::read_to_string("/proc/net/route")
            .map(|t| parse_proc_net_route(&t))
            .unwrap_or_default()
    }
    #[cfg(target_os = "macos")]
    {
        crate::neigh::run(&["/usr/sbin/netstat", "netstat"], &["-rn", "-f", "inet"])
            .map(|t| parse_netstat_rn(&t))
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    {
        Vec::new()
    }
}

/// The MAC address of `gateway`, from the neighbour table: the entry on
/// `interface`, else one for that address that names no interface. An
/// entry on another interface is never used: the same address can be a
/// different router there.
pub fn gateway_mac(gateway: Ipv4Addr, interface: &str, table: &[Neighbour]) -> Option<MacAddr> {
    let mut of_addr = table.iter().filter(|n| n.addr == IpAddr::V4(gateway));
    let on_iface = of_addr
        .clone()
        .find(|n| n.interface.as_deref() == Some(interface));
    on_iface
        .or_else(|| of_addr.find(|n| n.interface.is_none()))
        .map(|n| n.mac)
}

/// The network a scan ran on, as Discovery remembers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkIdentity {
    /// The interface's whole subnet (not only the part scanned), so a scan
    /// of `192.168.1.0/25` and one of `192.168.1.0/24` are the same network.
    pub subnet: Network,
    pub interface: String,
    /// Its default gateway, when it has one on this subnet.
    pub gateway: Option<Ipv4Addr>,
    /// The gateway's MAC address, when the neighbour table has it.
    pub gateway_mac: Option<MacAddr>,
    /// The Wi-Fi network's name, when known (see [`wifi_name`]).
    pub wifi: Option<String>,
}

/// Which attached network a scan of `scanned` ran on: the interface whose
/// subnet holds the scanned range's first address (the narrowest when
/// several do), its gateway on that subnet and the gateway's MAC. `None`
/// when the range is not on an attached subnet (a routed or VPN scan:
/// there is no gateway MAC to know it by). The Wi-Fi name is left out.
pub fn identify(
    scanned: Network,
    interfaces: &[Interface],
    gateways: &[Gateway],
    table: &[Neighbour],
) -> Option<NetworkIdentity> {
    let iface = interfaces
        .iter()
        .filter(|i| i.network.contains(scanned.base()))
        .max_by_key(|i| i.network.prefix())?;
    let gateway = gateways
        .iter()
        .find(|g| g.interface == iface.name && iface.network.contains(g.addr))
        .map(|g| g.addr);
    Some(NetworkIdentity {
        subnet: iface.network,
        interface: iface.name.clone(),
        gateway,
        gateway_mac: gateway.and_then(|g| gateway_mac(g, &iface.name, table)),
        wifi: None,
    })
}

/// [`identify`] with this computer's interfaces, gateways and neighbour
/// table, and the Wi-Fi name. Runs system tools: call it off the UI
/// thread, after the scan (whose packets fill the neighbour table).
pub fn current(scanned: Network) -> Option<NetworkIdentity> {
    let mut id = identify(
        scanned,
        &interfaces(),
        &gateways(),
        &crate::neigh::read_table(),
    )?;
    id.wifi = wifi_name(&id.interface);
    Some(id)
}

/// The identity of a network this computer reaches through its router,
/// not one it is on: `subnet` itself, with the interface, gateway and
/// gateway MAC of the first default route (the one the system prefers),
/// the local network the traffic to `to` leaves from. `None` when `to` is
/// on an attached network, there is no default route, or the router's MAC
/// is not in the neighbour table (nothing then tells two networks with
/// the same addresses apart). The Wi-Fi name is left out.
///
/// Limit: the route used is the first default route, not the route the
/// system would pick for `to`. A network reached through a split-tunnel VPN
/// or a more specific route is therefore remembered under the default
/// router's MAC; that is right only for traffic that follows the default
/// route.
pub fn route_identity(
    subnet: Network,
    to: Ipv4Addr,
    interfaces: &[Interface],
    gateways: &[Gateway],
    table: &[Neighbour],
) -> Option<NetworkIdentity> {
    if interfaces.iter().any(|i| i.network.contains(to)) {
        return None;
    }
    let (gateway, iface) = gateways.iter().find_map(|g| {
        let i = interfaces
            .iter()
            .find(|i| i.name == g.interface && i.network.contains(g.addr))?;
        Some((g.addr, i))
    })?;
    let mac = gateway_mac(gateway, &iface.name, table)?;
    Some(NetworkIdentity {
        subnet,
        interface: iface.name.clone(),
        gateway: Some(gateway),
        gateway_mac: Some(mac),
        wifi: None,
    })
}

/// [`route_identity`] with this computer's interfaces, gateways and
/// neighbour table, and the Wi-Fi name of the network the route leaves
/// from. Runs system tools: call it off the UI thread.
pub fn routed(subnet: Network, to: Ipv4Addr) -> Option<NetworkIdentity> {
    let mut id = route_identity(
        subnet,
        to,
        &interfaces(),
        &gateways(),
        &crate::neigh::read_table(),
    )?;
    id.wifi = wifi_name(&id.interface);
    Some(id)
}

/// A Wi-Fi name as a tool printed it, made safe to show: hidden
/// characters removed and cut to [`MAX_WIFI_CHARS`].
pub fn clean_wifi(raw: &str) -> Option<String> {
    clean_text(raw.lines().next().unwrap_or_default(), MAX_WIFI_CHARS)
}

/// The SSID of the active network in `nmcli -t -f active,ssid dev wifi`
/// output (`yes:Home`, with `:` and `\` escaped by a backslash).
pub fn parse_nmcli_active(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let rest = l.strip_prefix("yes:")?;
        let mut out = String::new();
        let mut esc = false;
        for c in rest.chars() {
            if esc {
                out.push(c);
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else {
                out.push(c);
            }
        }
        clean_wifi(&out)
    })
}

/// The name of the Wi-Fi network `interface` is on, when the system tells
/// it without admin rights (never on macOS, see the module docs).
pub fn wifi_name(interface: &str) -> Option<String> {
    // An interface name never starts with '-' (it would read as an option).
    if interface.is_empty() || interface.starts_with('-') {
        return None;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        crate::neigh::run(
            &["iwgetid", "/usr/sbin/iwgetid", "/sbin/iwgetid"],
            &["-r", interface],
        )
        .and_then(|t| clean_wifi(&t))
        .or_else(|| {
            crate::neigh::run(
                &["nmcli", "/usr/bin/nmcli"],
                &[
                    "-t",
                    "-f",
                    "active,ssid",
                    "dev",
                    "wifi",
                    "list",
                    "ifname",
                    interface,
                    "--rescan",
                    "no",
                ],
            )
            .and_then(|t| parse_nmcli_active(&t))
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}
