// SPDX-License-Identifier: GPL-3.0-or-later
//! What a managed switch knows about its network, read over SNMP
//! ([`crate::snmp`]): its ports (IF-MIB), the neighbours on each port it
//! learned over LLDP (LLDP-MIB, every vendor) and CDP (Cisco's
//! CISCO-CDP-MIB), and its forwarding table (Q-BRIDGE-MIB, else
//! BRIDGE-MIB): which MAC addresses it reaches through which port.
//!
//! [`placements`] puts each MAC address on the port it is plugged into:
//! a port that leads to another switch (an uplink) is passed over, and of
//! the ports left the one with the fewest addresses wins.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::Ipv4Addr;

use crate::snmp::{Client, Error, Oid, Value, Walk};

pub const SYSTEM: &[u32] = &[1, 3, 6, 1, 2, 1, 1];
const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
const SYS_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 5, 0];
pub const IF_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 2];
pub const IF_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, 1];
/// dot1dBasePortIfIndex: bridge port to ifIndex.
pub const BASE_PORT_IF: &[u32] = &[1, 3, 6, 1, 2, 1, 17, 1, 4, 1, 2];
/// dot1qTpFdbPort and dot1qTpFdbStatus: index fdbId and the MAC.
pub const QFDB_PORT: &[u32] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 2, 2, 1, 2];
pub const QFDB_STATUS: &[u32] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 2, 2, 1, 3];
/// dot1dTpFdbPort and dot1dTpFdbStatus: index the MAC.
pub const FDB_PORT: &[u32] = &[1, 3, 6, 1, 2, 1, 17, 4, 3, 1, 2];
pub const FDB_STATUS: &[u32] = &[1, 3, 6, 1, 2, 1, 17, 4, 3, 1, 3];
/// lldpLocPortEntry: index lldpLocPortNum.
pub const LLDP_LOC_PORT: &[u32] = &[1, 0, 8802, 1, 1, 2, 1, 3, 7, 1];
/// lldpRemEntry: index timeMark, lldpLocPortNum, lldpRemIndex.
pub const LLDP_REM: &[u32] = &[1, 0, 8802, 1, 1, 2, 1, 4, 1, 1];
/// lldpRemManAddrEntry: the same index, then the address.
pub const LLDP_REM_MAN: &[u32] = &[1, 0, 8802, 1, 1, 2, 1, 4, 2, 1];
/// cdpCacheEntry: index ifIndex, cdpCacheDeviceIndex.
pub const CDP_CACHE: &[u32] = &[1, 3, 6, 1, 4, 1, 9, 9, 23, 1, 2, 1, 1];

/// A forwarding table entry the switch learned (status `learned(3)`);
/// others (its own addresses, static ones) are skipped.
const LEARNED: i64 = 3;

/// What a neighbour is, from the capabilities it announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Switch,
    Router,
    AccessPoint,
    Phone,
    Host,
    Other,
}

impl Kind {
    /// The key the API uses.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Switch => "switch",
            Kind::Router => "router",
            Kind::AccessPoint => "access_point",
            Kind::Phone => "phone",
            Kind::Host => "host",
            Kind::Other => "other",
        }
    }

    /// A switch or router: a port that leads to one is an uplink.
    pub fn is_infrastructure(self) -> bool {
        matches!(self, Kind::Switch | Kind::Router)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Lldp,
    Cdp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Lldp => "LLDP",
            Protocol::Cdp => "CDP",
        }
    }
}

/// A device on the other end of a port that told the switch about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neighbour {
    pub protocol: Protocol,
    /// Its system name (LLDP) or device ID (CDP).
    pub name: Option<String>,
    /// Its own port's name.
    pub port: Option<String>,
    pub address: Option<Ipv4Addr>,
    /// LLDP's chassis ID, when it is a MAC address.
    pub chassis_mac: Option<[u8; 6]>,
    /// Its system description (LLDP) or platform (CDP).
    pub description: Option<String>,
    pub kind: Kind,
}

/// One of the switch's ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    /// The ifIndex (or the LLDP port number of a port IF-MIB did not list).
    pub index: u32,
    pub name: String,
    pub neighbours: Vec<Neighbour>,
    /// The MAC addresses the switch reaches through it.
    pub macs: Vec<[u8; 6]>,
}

impl Port {
    /// It leads to another switch or a router.
    pub fn is_uplink(&self) -> bool {
        self.neighbours.iter().any(|n| n.kind.is_infrastructure())
    }
}

/// What one switch knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Learned {
    pub sys_name: Option<String>,
    pub sys_descr: Option<String>,
    /// Ports with a neighbour or an address, by ifIndex.
    pub ports: Vec<Port>,
}

/// Walks what [`parse`] reads. A switch that does not answer the system
/// group is an error; tables it does not have are empty.
pub async fn poll(client: &mut Client) -> Result<Walk, Error> {
    let mut all = client.walk(SYSTEM).await?;
    if all.is_empty() {
        return Err(Error::Refused(
            "nothing in the system group (check the community's or user's view)".into(),
        ));
    }
    for root in [
        IF_NAME,
        IF_DESCR,
        BASE_PORT_IF,
        LLDP_LOC_PORT,
        LLDP_REM,
        LLDP_REM_MAN,
        CDP_CACHE,
    ] {
        all.extend(client.walk(root).await?);
    }
    let q = client.walk(QFDB_PORT).await?;
    if q.is_empty() {
        all.extend(client.walk(FDB_PORT).await?);
        all.extend(client.walk(FDB_STATUS).await?);
    } else {
        all.extend(q);
        all.extend(client.walk(QFDB_STATUS).await?);
    }
    Ok(all)
}

/// The rows under `root`: the rest of each OID and the value.
fn under<'a>(w: &'a Walk, root: &'a [u32]) -> impl Iterator<Item = (&'a [u32], &'a Value)> + 'a {
    w.iter()
        .filter_map(move |(o, v)| o.strip_prefix(root).map(|rest| (rest, v)))
}

fn text(v: &Value) -> Option<String> {
    v.as_text().filter(|s| !s.is_empty())
}

fn mac_of(b: &[u8]) -> Option<[u8; 6]> {
    b.try_into().ok()
}

pub fn mac_text(m: &[u8; 6]) -> String {
    m.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A port ID: text when it reads as text, else a MAC address.
fn id_text(v: &Value) -> Option<String> {
    let b = v.as_bytes()?;
    if b.len() == 6 && b.iter().any(|c| !c.is_ascii_graphic()) {
        return mac_of(b).map(|m| mac_text(&m));
    }
    text(v)
}

/// LLDP's capability BITS (bit 0 is the first byte's top bit).
fn lldp_kind(caps: Option<&[u8]>, descr: Option<&str>) -> Kind {
    let b = caps.and_then(|c| c.first()).copied().unwrap_or(0);
    let (bridge, ap, router, phone, station) = (
        b & 0x20 != 0,
        b & 0x10 != 0,
        b & 0x08 != 0,
        b & 0x04 != 0,
        b & 0x01 != 0,
    );
    if phone {
        Kind::Phone
    } else if ap {
        Kind::AccessPoint
    } else if bridge {
        Kind::Switch
    } else if router {
        Kind::Router
    } else if station {
        Kind::Host
    } else if descr.is_some_and(|d| d.to_ascii_lowercase().contains("access point")) {
        Kind::AccessPoint
    } else {
        Kind::Other
    }
}

/// CDP's capability bits (a 32-bit number).
fn cdp_kind(caps: Option<&[u8]>, platform: Option<&str>) -> Kind {
    let n = caps
        .map(|c| c.iter().fold(0u32, |a, &x| (a << 8) | x as u32))
        .unwrap_or(0);
    let platform = platform.unwrap_or("").to_ascii_uppercase();
    if n & 0x80 != 0 || platform.contains("PHONE") {
        Kind::Phone
    } else if platform.contains("AIR-") || platform.contains(" AP") {
        Kind::AccessPoint
    } else if n & 0x08 != 0 || n & 0x04 != 0 {
        Kind::Switch
    } else if n & 0x01 != 0 {
        Kind::Router
    } else if n & 0x02 != 0 {
        Kind::Switch
    } else if n & 0x10 != 0 {
        Kind::Host
    } else {
        Kind::Other
    }
}

/// What a walk says.
pub fn parse(w: &Walk) -> Learned {
    let get = |o: &[u32]| w.iter().find(|(x, _)| x == o).map(|(_, v)| v);
    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    for (rest, v) in under(w, IF_DESCR) {
        if let ([i], Some(t)) = (rest, text(v)) {
            names.insert(*i, t);
        }
    }
    for (rest, v) in under(w, IF_NAME) {
        if let ([i], Some(t)) = (rest, text(v)) {
            names.insert(*i, t);
        }
    }
    let mut ports: BTreeMap<u32, Port> = BTreeMap::new();
    fn port<'a>(
        ports: &'a mut BTreeMap<u32, Port>,
        names: &BTreeMap<u32, String>,
        i: u32,
        fallback: Option<&str>,
    ) -> &'a mut Port {
        ports.entry(i).or_insert_with(|| Port {
            index: i,
            name: names
                .get(&i)
                .cloned()
                .or_else(|| fallback.map(str::to_string))
                .unwrap_or_else(|| format!("port {i}")),
            neighbours: Vec::new(),
            macs: Vec::new(),
        })
    }

    // LLDP's own port numbers, matched to ifIndex by name when they can be.
    let mut loc: BTreeMap<u32, (Option<String>, Option<String>)> = BTreeMap::new();
    for (rest, v) in under(w, LLDP_LOC_PORT) {
        if let [col, n] = rest {
            let e = loc.entry(*n).or_default();
            match col {
                3 => e.0 = id_text(v),
                4 => e.1 = text(v),
                _ => {}
            }
        }
    }
    let by_name: HashMap<String, u32> = names
        .iter()
        .map(|(i, n)| (n.to_ascii_lowercase(), *i))
        .collect();
    let lldp_port = |n: u32| -> (u32, Option<String>) {
        let (id, desc) = loc.get(&n).cloned().unwrap_or_default();
        for t in [&id, &desc].into_iter().flatten() {
            if let Some(i) = by_name.get(&t.to_ascii_lowercase()) {
                return (*i, None);
            }
        }
        // Most switches number LLDP ports by ifIndex.
        (n, desc.or(id))
    };

    // LLDP neighbours.
    let mut rem: BTreeMap<(u32, u32), HashMap<u32, &Value>> = BTreeMap::new();
    for (rest, v) in under(w, LLDP_REM) {
        if let [col, _time, local, idx] = rest {
            rem.entry((*local, *idx)).or_default().insert(*col, v);
        }
    }
    let mut man: HashMap<(u32, u32), Ipv4Addr> = HashMap::new();
    for (rest, _) in under(w, LLDP_REM_MAN) {
        if let [_col, _time, local, idx, 1, 4, a, b, c, d] = rest {
            let ok = [a, b, c, d].iter().all(|x| **x <= 255);
            if ok {
                man.entry((*local, *idx))
                    .or_insert(Ipv4Addr::new(*a as u8, *b as u8, *c as u8, *d as u8));
            }
        }
    }
    for ((local, idx), cols) in &rem {
        let chassis_sub = cols.get(&4).and_then(|v| v.as_int());
        let chassis = cols.get(&5).and_then(|v| v.as_bytes());
        let chassis_mac = (chassis_sub == Some(4))
            .then(|| chassis.and_then(mac_of))
            .flatten();
        let description = cols.get(&10).and_then(|v| text(v));
        let name = cols.get(&9).and_then(|v| text(v)).or_else(|| {
            (chassis_sub == Some(7))
                .then(|| cols.get(&5).and_then(|v| text(v)))
                .flatten()
        });
        let n = Neighbour {
            protocol: Protocol::Lldp,
            name,
            port: cols
                .get(&7)
                .and_then(|v| id_text(v))
                .or_else(|| cols.get(&8).and_then(|v| text(v))),
            address: man.get(&(*local, *idx)).copied(),
            chassis_mac,
            kind: lldp_kind(
                cols.get(&12).and_then(|v| v.as_bytes()),
                description.as_deref(),
            ),
            description,
        };
        let (i, fallback) = lldp_port(*local);
        port(&mut ports, &names, i, fallback.as_deref())
            .neighbours
            .push(n);
    }

    // CDP neighbours.
    let mut cdp: BTreeMap<(u32, u32), HashMap<u32, &Value>> = BTreeMap::new();
    for (rest, v) in under(w, CDP_CACHE) {
        if let [col, ifindex, dev] = rest {
            cdp.entry((*ifindex, *dev)).or_default().insert(*col, v);
        }
    }
    for ((ifindex, _), cols) in &cdp {
        let address = match (
            cols.get(&3).and_then(|v| v.as_int()),
            cols.get(&4).and_then(|v| v.as_bytes()),
        ) {
            (Some(1), Some(&[a, b, c, d])) => Some(Ipv4Addr::new(a, b, c, d)),
            _ => None,
        };
        let platform = cols.get(&8).and_then(|v| text(v));
        let n = Neighbour {
            protocol: Protocol::Cdp,
            name: cols.get(&6).and_then(|v| text(v)),
            port: cols.get(&7).and_then(|v| text(v)),
            address,
            chassis_mac: None,
            kind: cdp_kind(cols.get(&9).and_then(|v| v.as_bytes()), platform.as_deref()),
            description: platform,
        };
        // A neighbour heard over both is kept once (LLDP's).
        let p = port(&mut ports, &names, *ifindex, None);
        let same = p.neighbours.iter().any(|m| {
            m.name.as_deref().map(str::to_ascii_lowercase)
                == n.name.as_deref().map(str::to_ascii_lowercase)
                && n.name.is_some()
        });
        if !same {
            p.neighbours.push(n);
        }
    }

    // The forwarding table: bridge port to ifIndex.
    let mut base: HashMap<u32, u32> = HashMap::new();
    for (rest, v) in under(w, BASE_PORT_IF) {
        if let ([bp], Some(i)) = (rest, v.as_int()) {
            base.insert(*bp, i as u32);
        }
    }
    let mut status: HashMap<Oid, i64> = HashMap::new();
    for root in [QFDB_STATUS, FDB_STATUS] {
        for (rest, v) in under(w, root) {
            if let Some(s) = v.as_int() {
                status.insert(rest.to_vec(), s);
            }
        }
    }
    let mut seen: HashSet<(u32, [u8; 6])> = HashSet::new();
    for root in [QFDB_PORT, FDB_PORT] {
        for (rest, v) in under(w, root) {
            // Q-BRIDGE: fdbId and six arcs; BRIDGE: six arcs.
            let m = match rest.len() {
                7 => &rest[1..],
                6 => rest,
                _ => continue,
            };
            if status.get(rest).is_some_and(|s| *s != LEARNED) {
                continue;
            }
            let Some(bp) = v.as_int().filter(|p| *p > 0) else {
                continue;
            };
            if m.iter().any(|x| *x > 255) {
                continue;
            }
            let mac = [
                m[0] as u8, m[1] as u8, m[2] as u8, m[3] as u8, m[4] as u8, m[5] as u8,
            ];
            let i = base.get(&(bp as u32)).copied().unwrap_or(bp as u32);
            if seen.insert((i, mac)) {
                port(&mut ports, &names, i, None).macs.push(mac);
            }
        }
    }
    for p in ports.values_mut() {
        p.macs.sort();
    }
    Learned {
        sys_name: get(SYS_NAME).and_then(text),
        sys_descr: get(SYS_DESCR).and_then(text),
        ports: ports.into_values().collect(),
    }
}

/// Where a MAC address is plugged in: switch `switch` (its place in the
/// list given) and the port's index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub mac: [u8; 6],
    pub switch: usize,
    pub port: u32,
}

/// Puts each MAC address that a switch reaches through a port that is
/// not an uplink on that port (the one with the fewest addresses when
/// several are). `uplink(switch, port)` adds what the caller knows (a
/// neighbour that is one of the switches polled).
pub fn placements(switches: &[&Learned], uplink: impl Fn(usize, &Port) -> bool) -> Vec<Placement> {
    let mut best: BTreeMap<[u8; 6], (usize, usize, u32)> = BTreeMap::new();
    for (s, l) in switches.iter().enumerate() {
        for p in &l.ports {
            if p.is_uplink() || uplink(s, p) {
                continue;
            }
            for m in &p.macs {
                let n = p.macs.len();
                match best.get(m) {
                    Some((_, have, _)) if *have <= n => {}
                    _ => {
                        best.insert(*m, (s, n, p.index));
                    }
                }
            }
        }
    }
    best.into_iter()
        .map(|(mac, (switch, _, port))| Placement { mac, switch, port })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities() {
        assert_eq!(lldp_kind(Some(&[0x28, 0]), None), Kind::Switch);
        assert_eq!(lldp_kind(Some(&[0x24, 0]), None), Kind::Phone);
        assert_eq!(lldp_kind(Some(&[0x30, 0]), None), Kind::AccessPoint);
        assert_eq!(lldp_kind(Some(&[0x08, 0]), None), Kind::Router);
        assert_eq!(lldp_kind(Some(&[0x01, 0]), None), Kind::Host);
        assert_eq!(
            lldp_kind(None, Some("Ubiquiti Access Point")),
            Kind::AccessPoint
        );
        assert_eq!(
            cdp_kind(Some(&[0, 0, 0, 0x28]), Some("cisco WS-C2960X-48FPD-L")),
            Kind::Switch
        );
        assert_eq!(
            cdp_kind(Some(&[0, 0, 0x04, 0x90]), Some("Cisco IP Phone 8845")),
            Kind::Phone
        );
        assert_eq!(
            cdp_kind(Some(&[0, 0, 0, 0x02]), Some("cisco AIR-AP2802I-B-K9")),
            Kind::AccessPoint
        );
        assert_eq!(
            cdp_kind(Some(&[0, 0, 0, 0x01]), Some("cisco ISR4331")),
            Kind::Router
        );
    }
}
