// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which addresses the relay connects to.
//!
//! Any signed-in user can ask the relay for any address, so without rules
//! it would let them reach what only the server can: services on the
//! server itself, its container network, or a cloud provider's metadata
//! service (which hands out credentials). The rules, in order:
//!
//! 1. Never an address in `OPNTERM_RELAY_DENY`.
//! 2. With `OPNTERM_RELAY_ALLOW` set: exactly the addresses in it (the
//!    admin's choice wins over the built-in rules, to reach a host on this
//!    machine, say).
//! 3. Otherwise anything but the built-in list: loopback, "this network",
//!    link-local (which holds 169.254.169.254, the metadata service),
//!    multicast and reserved ranges, the other known metadata addresses,
//!    the server's own addresses and, in a container, the container's
//!    networks.
//!
//! An IPv6 address that carries an IPv4 one (IPv4-mapped or -compatible,
//! NAT64 `64:ff9b::/96`, 6to4 `2002::/16`) is checked as that IPv4 address
//! too, so `64:ff9b::a9fe:a9fe` is refused like 169.254.169.254.

use crate::config::{Cidr, RelayConfig};
use std::net::IpAddr;

/// Never connected to unless `OPNTERM_RELAY_ALLOW` names them.
const BUILT_IN: &[&str] = &[
    "0.0.0.0/8",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "224.0.0.0/4",
    "240.0.0.0/4",
    // Alibaba Cloud metadata; Azure's platform address (WireServer).
    "100.100.100.200/32",
    "168.63.129.16/32",
    // AWS's and Google Cloud's IPv6 metadata.
    "fd00:ec2::254/128",
    "fd20:ce::254/128",
    // Local-use NAT64 (embeds IPv4 in a way that varies), and Teredo.
    "64:ff9b:1::/48",
    "2001::/32",
    "::/128",
    "::1/128",
    "fe80::/10",
    "ff00::/8",
];

#[derive(Debug, Clone)]
pub struct Policy {
    allow: Vec<Cidr>,
    deny: Vec<Cidr>,
    built_in: Vec<Cidr>,
    /// This server's own addresses (never the networks they are on).
    own: Vec<Cidr>,
}

/// The one port of the server's own machine it connects to: its SSH, which
/// asks for a login. Anything else there may trust its own machine.
const OWN_SSH: u16 = 22;

impl Policy {
    /// `own`: this server's addresses and (in a container) networks.
    pub fn new(config: &RelayConfig, own: Vec<Cidr>) -> Policy {
        let mut built_in: Vec<Cidr> = BUILT_IN
            .iter()
            .map(|s| Cidr::parse(s).expect("valid built-in CIDR"))
            .collect();
        let full = |c: &Cidr| c.prefix == if c.addr.is_ipv4() { 32 } else { 128 };
        let (own, networks): (Vec<Cidr>, Vec<Cidr>) = own.into_iter().partition(full);
        built_in.extend(networks);
        Policy {
            allow: config.allow.clone(),
            deny: config.deny.clone(),
            built_in,
            own,
        }
    }

    /// [`Policy::refuses`], for a connection to `port`: a host that is the
    /// server's own machine can be signed in to over SSH.
    pub fn refuses_at(&self, ip: IpAddr, port: u16) -> Option<String> {
        self.check(ip, port == OWN_SSH)
    }

    /// `None` if the relay may connect to `ip`, else why not (shown to the
    /// user, so it names only the address they asked for).
    pub fn refuses(&self, ip: IpAddr) -> Option<String> {
        self.check(ip, false)
    }

    fn check(&self, ip: IpAddr, own_ssh: bool) -> Option<String> {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
            v4 => v4,
        };
        // The address and the IPv4 address inside it, if any.
        let both = [Some(ip), embedded_v4(ip)];
        let hits = |list: &[Cidr]| {
            both.iter()
                .flatten()
                .any(|a| list.iter().any(|c| c.contains(*a)))
        };
        if hits(&self.deny) {
            return Some(format!(
                "the server's admin does not allow connections to {ip}"
            ));
        }
        if !self.allow.is_empty() {
            return (!self.allow.iter().any(|c| c.contains(ip)))
                .then(|| format!("the server's admin allows connections only to some networks, and {ip} is not in them"));
        }
        if hits(&self.built_in) {
            return Some(format!(
                "{ip} is the server itself or a network only the server can reach"
            ));
        }
        (hits(&self.own) && !own_ssh).then(|| {
            format!("{ip} is the server itself, which it connects to over SSH on port 22 only")
        })
    }
}

/// The IPv4 address an IPv6 one carries: IPv4-compatible (`::a.b.c.d`),
/// NAT64 (`64:ff9b::a.b.c.d`) or 6to4 (`2002:aabb:ccdd::`).
fn embedded_v4(ip: IpAddr) -> Option<IpAddr> {
    let IpAddr::V6(v6) = ip else { return None };
    let s = v6.segments();
    let last = |a: u16, b: u16| {
        Some(IpAddr::V4(std::net::Ipv4Addr::from(
            (u32::from(a) << 16) | u32::from(b),
        )))
    };
    match s {
        [0, 0, 0, 0, 0, 0, a, b] if (a, b) != (0, 0) && (a, b) != (0, 1) => last(a, b),
        [0x64, 0xff9b, 0, 0, 0, 0, a, b] => last(a, b),
        [0x2002, a, b, ..] => last(a, b),
        _ => None,
    }
}

/// This server's own addresses, and in a container also the networks they
/// are on (the container's private networks, where other services of the
/// same deployment live). On the host itself only the addresses: their
/// networks are usually the LAN the user wants to reach. So too for a
/// container with host networking (`container_networks` false): its
/// networks are the machine's.
pub fn own_networks(container_networks: bool) -> Vec<Cidr> {
    let in_container = container_networks
        && (std::path::Path::new("/.dockerenv").exists()
            || std::path::Path::new("/run/.containerenv").exists());
    let mut out = Vec::new();
    for (addr, prefix) in interface_addresses() {
        if addr.is_loopback() {
            continue;
        }
        let max = if addr.is_ipv4() { 32 } else { 128 };
        out.push(Cidr { addr, prefix: max });
        if in_container && prefix < max {
            out.push(Cidr { addr, prefix });
        }
    }
    out
}

#[cfg(unix)]
fn interface_addresses() -> Vec<(IpAddr, u8)> {
    let Ok(addrs) = nix::ifaddrs::getifaddrs() else {
        tracing::warn!("could not list this server's network addresses");
        return Vec::new();
    };
    let mut out = Vec::new();
    for a in addrs {
        let (Some(addr), Some(mask)) = (a.address, a.netmask) else {
            continue;
        };
        if let (Some(ip), Some(m)) = (addr.as_sockaddr_in(), mask.as_sockaddr_in()) {
            out.push((IpAddr::V4(ip.ip()), u32::from(m.ip()).count_ones() as u8));
        } else if let (Some(ip), Some(m)) = (addr.as_sockaddr_in6(), mask.as_sockaddr_in6()) {
            out.push((IpAddr::V6(ip.ip()), u128::from(m.ip()).count_ones() as u8));
        }
    }
    out
}

#[cfg(not(unix))]
fn interface_addresses() -> Vec<(IpAddr, u8)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn built_in_rules() {
        let own = vec![Cidr::parse("172.18.0.5/32").unwrap()];
        let p = Policy::new(&RelayConfig::default(), own);
        for bad in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "169.254.169.254",
            "100.100.100.200",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00:ec2::254",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "172.18.0.5",
            "168.63.129.16",
            "fd20:ce::254",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2002:a9fe:a9fe::1",
            "64:ff9b:1::5",
            "2001:0:4136:e378::1",
            "::ac12:5",
        ] {
            assert!(p.refuses(ip(bad)).is_some(), "{bad}");
        }
        for ok in [
            "192.168.1.10",
            "10.0.0.5",
            "172.18.0.6",
            "8.8.8.8",
            "2001:db8::1",
            "fd12::1",
            "64:ff9b::c0a8:10a",
            "2002:c0a8:10a::",
        ] {
            assert_eq!(p.refuses(ip(ok)), None, "{ok}");
        }
    }

    #[test]
    fn the_servers_own_machine_is_reached_over_ssh_only() {
        // Its address, and as in a container the network it is on.
        let own = ["192.168.1.5/32", "172.18.0.5/32", "172.18.0.0/16"]
            .map(|s| Cidr::parse(s).unwrap())
            .to_vec();
        let p = Policy::new(&RelayConfig::default(), own.clone());
        assert_eq!(p.refuses_at(ip("192.168.1.5"), 22), None);
        assert_eq!(p.refuses_at(ip("::ffff:192.168.1.5"), 22), None);
        for port in [23, 80, 443, 2375, 8740] {
            assert!(
                p.refuses_at(ip("192.168.1.5"), port).is_some(),
                "port {port}"
            );
        }
        // Scans and anything without a port still leave it alone.
        assert!(p.refuses(ip("192.168.1.5")).is_some());
        // A container's private network and loopback stay closed.
        for bad in ["172.18.0.5", "172.18.0.1", "127.0.0.1", "::1"] {
            assert!(p.refuses_at(ip(bad), 22).is_some(), "{bad}");
        }
        // The admin's lists still win.
        let cfg = RelayConfig {
            deny: vec![Cidr::parse("192.168.1.5").unwrap()],
            ..RelayConfig::default()
        };
        assert!(
            Policy::new(&cfg, own)
                .refuses_at(ip("192.168.1.5"), 22)
                .is_some()
        );
    }

    #[test]
    fn admin_lists() {
        let cfg = RelayConfig {
            allow: vec![
                Cidr::parse("192.168.1.0/24").unwrap(),
                Cidr::parse("127.0.0.1").unwrap(),
            ],
            deny: vec![Cidr::parse("192.168.1.1").unwrap()],
            ..RelayConfig::default()
        };
        let p = Policy::new(&cfg, Vec::new());
        assert_eq!(p.refuses(ip("192.168.1.20")), None);
        // Allowed by name, though built in.
        assert_eq!(p.refuses(ip("127.0.0.1")), None);
        assert!(p.refuses(ip("127.0.0.2")).is_some());
        // Deny wins.
        assert!(
            p.refuses(ip("192.168.1.1"))
                .unwrap()
                .contains("does not allow")
        );
        // Not in the allow list.
        assert!(
            p.refuses(ip("10.0.0.1"))
                .unwrap()
                .contains("only to some networks")
        );
        assert!(p.refuses(ip("169.254.169.254")).is_some());
        // Deny also catches an IPv4 address carried in IPv6.
        assert!(p.refuses(ip("64:ff9b::c0a8:101")).is_some());
    }
}
