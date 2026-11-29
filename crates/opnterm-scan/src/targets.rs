// SPDX-License-Identifier: GPL-3.0-or-later
//! What to scan: a subnet (`10.0.9.0/24`), a range (`10.0.9.10-10.0.9.50` or
//! `10.0.9.10-50`) or one address, turned into the addresses to probe.

use std::fmt;
use std::net::Ipv4Addr;

/// The most addresses one scan probes (a /22).
pub const MAX_TARGETS: usize = 1024;

/// An IPv4 network: a base address and a prefix length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    base: Ipv4Addr,
    prefix: u8,
}

impl Network {
    /// The network containing `addr` with `prefix` bits (0–32); host bits
    /// of `addr` are cleared.
    pub fn new(addr: Ipv4Addr, prefix: u8) -> Option<Network> {
        (prefix <= 32).then(|| Network {
            base: Ipv4Addr::from(u32::from(addr) & mask(prefix)),
            prefix,
        })
    }

    pub fn base(&self) -> Ipv4Addr {
        self.base
    }

    pub fn prefix(&self) -> u8 {
        self.prefix
    }

    pub fn contains(&self, addr: Ipv4Addr) -> bool {
        u32::from(addr) & mask(self.prefix) == u32::from(self.base)
    }

    /// How many addresses the network has (including network and broadcast).
    pub fn size(&self) -> u64 {
        1u64 << (32 - u32::from(self.prefix))
    }

    /// The addresses devices can have: without the network and broadcast
    /// addresses, except on /31 and /32 where every address is usable.
    fn usable(&self) -> (u32, u32) {
        let first = u32::from(self.base);
        let last = first | !mask(self.prefix);
        if self.prefix >= 31 {
            (first, last)
        } else {
            (first + 1, last - 1)
        }
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.base, self.prefix)
    }
}

/// The netmask for `prefix` bits.
pub fn mask(prefix: u8) -> u32 {
    match prefix {
        0 => 0,
        p => u32::MAX << (32 - u32::from(p.min(32))),
    }
}

/// A prefix length from a dotted netmask (`255.255.255.0` → 24), when the
/// mask is contiguous.
pub fn prefix_of(netmask: Ipv4Addr) -> Option<u8> {
    let m = u32::from(netmask);
    let ones = m.leading_ones();
    (m.checked_shl(ones).unwrap_or(0) == 0).then_some(ones as u8)
}

/// What the user typed, understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Targets {
    Network(Network),
    Range(Ipv4Addr, Ipv4Addr),
    Single(Ipv4Addr),
}

impl Targets {
    /// Parses `10.0.9.0/24`, `10.0.9.10-10.0.9.50`, `10.0.9.10-50` or
    /// `10.0.9.7`. The error is a sentence for the dialog.
    pub fn parse(text: &str) -> Result<Targets, String> {
        let t = text.trim();
        if t.is_empty() {
            return Err("Enter a subnet such as 192.168.1.0/24, or a range.".into());
        }
        let bad = || {
            format!(
                "\u{201c}{t}\u{201d} is not a subnet or range. Use 192.168.1.0/24, \
                 192.168.1.10-192.168.1.50 or 192.168.1.10-50."
            )
        };
        if let Some((addr, prefix)) = t.split_once('/') {
            let addr: Ipv4Addr = addr.trim().parse().map_err(|_| bad())?;
            let prefix: u8 = prefix.trim().parse().map_err(|_| bad())?;
            return Network::new(addr, prefix)
                .map(Targets::Network)
                .ok_or_else(bad);
        }
        if let Some((from, to)) = t.split_once('-') {
            let from: Ipv4Addr = from.trim().parse().map_err(|_| bad())?;
            let to = to.trim();
            let to: Ipv4Addr = match to.parse::<u8>() {
                // "10.0.9.10-50": only the last number changes.
                Ok(last) => {
                    let o = from.octets();
                    Ipv4Addr::new(o[0], o[1], o[2], last)
                }
                Err(_) => to.parse().map_err(|_| bad())?,
            };
            if u32::from(to) < u32::from(from) {
                return Err(format!("The range ends before it starts ({from} to {to})."));
            }
            return Ok(Targets::Range(from, to));
        }
        t.parse().map(Targets::Single).map_err(|_| bad())
    }

    /// How many addresses would be probed.
    pub fn count(&self) -> u64 {
        let (a, b) = self.bounds();
        u64::from(b - a) + 1
    }

    fn bounds(&self) -> (u32, u32) {
        match self {
            Targets::Network(n) => n.usable(),
            Targets::Range(a, b) => (u32::from(*a), u32::from(*b)),
            Targets::Single(a) => (u32::from(*a), u32::from(*a)),
        }
    }

    /// The first address, for the reachability check.
    pub fn first(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.bounds().0)
    }

    /// Every address to probe, or why not (too many addresses).
    pub fn addresses(&self) -> Result<Vec<Ipv4Addr>, String> {
        let n = self.count();
        if n > MAX_TARGETS as u64 {
            return Err(format!(
                "That is {} addresses. Scan at most {} (a /22) at a time.",
                group(n),
                group(MAX_TARGETS as u64)
            ));
        }
        let (a, b) = self.bounds();
        Ok((a..=b).map(Ipv4Addr::from).collect())
    }
}

impl fmt::Display for Targets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Targets::Network(n) => n.fmt(f),
            Targets::Range(a, b) => write!(f, "{a}\u{2013}{b}"),
            Targets::Single(a) => a.fmt(f),
        }
    }
}

/// 65534 → "65,534".
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
