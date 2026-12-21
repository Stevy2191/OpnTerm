// SPDX-License-Identifier: GPL-3.0-or-later
//! The system's neighbour table (ARP for IPv4): which MAC address each
//! nearby device has. Read without admin rights:
//!
//! - **Linux:** `ip -4 neigh`, which has each entry's state, else
//!   `/proc/net/arp`.
//! - **macOS:** the routing sysctl (`NET_RT_FLAGS` with `RTF_LLINFO`), with
//!   `arp -an` as a fallback.
//!
//! An entry can outlive the device by minutes, so it only proves a device
//! is there now when the scan saw it confirmed: Linux says so in the
//! entry's state; on macOS the entry appeared, changed or was renewed
//! during the scan. The IPv6 parsers (`ip -6 neigh`, `ndp -an`) are kept
//! for later; scans are IPv4 only and do not read them.
//!
//! The parsers are plain functions over text or bytes, so they are tested
//! on every system with recorded output.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use crate::mac::{MacAddr, vendor_of};
use crate::{Device, Interface};

#[cfg(target_os = "macos")]
mod macos;

/// One entry of the neighbour table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neighbour {
    pub addr: IpAddr,
    pub mac: MacAddr,
    /// The interface it was seen on (`en0`, `eth0`), when known.
    pub interface: Option<String>,
    pub state: NeighState,
}

/// How fresh an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeighState {
    /// Linux `REACHABLE`: confirmed in the last half minute or so.
    Reachable,
    /// A static entry (Linux `PERMANENT`).
    Permanent,
    /// Linux `DELAY` or `PROBE`: being confirmed right now.
    Checking,
    /// Linux `STALE`: not confirmed lately; the device may be gone.
    Stale,
    /// macOS: when the entry expires (`rmx_expire`, seconds; 0 = never).
    /// It moves forward each time the device answers.
    Expires(i64),
    /// No state given (`/proc/net/arp`, `arp -an`).
    Unknown,
}

/// Whether an entry names one device: a unicast MAC (not zero, not a group
/// address) for an address that is not multicast or broadcast.
fn usable(addr: IpAddr, mac: MacAddr) -> bool {
    let addr_ok = match addr {
        IpAddr::V4(a) => !a.is_multicast() && !a.is_broadcast() && !a.is_unspecified(),
        IpAddr::V6(a) => !a.is_multicast() && !a.is_unspecified(),
    };
    addr_ok && mac.is_unicast()
}

fn entry(
    addr: IpAddr,
    mac: MacAddr,
    interface: Option<&str>,
    state: NeighState,
) -> Option<Neighbour> {
    usable(addr, mac).then(|| Neighbour {
        addr,
        mac,
        interface: interface.filter(|s| !s.is_empty()).map(str::to_string),
        state,
    })
}

/// An IPv6 address as the tools print it, without a `%en0` zone.
fn parse_v6(s: &str) -> Option<(Ipv6Addr, Option<&str>)> {
    match s.split_once('%') {
        Some((a, zone)) => Some((a.parse().ok()?, Some(zone))),
        None => Some((s.parse().ok()?, None)),
    }
}

/// Linux `/proc/net/arp`:
///
/// ```text
/// IP address       HW type     Flags       HW address            Mask     Device
/// 192.168.1.1      0x1         0x2         a4:83:e7:01:02:03     *        eth0
/// ```
///
/// Entries without the "complete" flag (0x2) are skipped: those addresses
/// did not answer. The flag stays set while an entry goes stale, so the
/// state is [`NeighState::Unknown`] (or `Permanent` for flag 0x4).
pub fn parse_proc_net_arp(text: &str) -> Vec<Neighbour> {
    const ATF_COM: u32 = 0x2;
    const ATF_PERM: u32 = 0x4;
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let [ip, _hw_type, flags, mac, _mask, dev, ..] = f[..] else {
                return None;
            };
            let flags = u32::from_str_radix(flags.trim_start_matches("0x"), 16).ok()?;
            if flags & ATF_COM == 0 {
                return None;
            }
            let state = if flags & ATF_PERM != 0 {
                NeighState::Permanent
            } else {
                NeighState::Unknown
            };
            entry(
                IpAddr::V4(ip.parse().ok()?),
                mac.parse().ok()?,
                Some(dev),
                state,
            )
        })
        .collect()
}

/// Linux `ip -4 neigh`, `ip -6 neigh` (or `ip neigh`):
///
/// ```text
/// fe80::1 dev eth0 lladdr a4:83:e7:01:02:03 router REACHABLE
/// 2001:db8::7 dev eth0 FAILED
/// ```
///
/// Entries without a link-layer address, or that failed, are skipped.
pub fn parse_ip_neigh(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let addr: IpAddr = f.first()?.parse().ok()?;
            let after = |key: &str| {
                f.iter()
                    .position(|w| *w == key)
                    .and_then(|i| f.get(i + 1).copied())
            };
            let state = match f.last().copied().unwrap_or_default() {
                "REACHABLE" => NeighState::Reachable,
                "PERMANENT" => NeighState::Permanent,
                "DELAY" | "PROBE" => NeighState::Checking,
                "STALE" => NeighState::Stale,
                "FAILED" | "INCOMPLETE" | "NOARP" | "NONE" => return None,
                _ => NeighState::Unknown,
            };
            entry(addr, after("lladdr")?.parse().ok()?, after("dev"), state)
        })
        .collect()
}

/// macOS `arp -an`:
///
/// ```text
/// ? (192.168.1.1) at a4:83:e7:1:2:3 on en0 ifscope [ethernet]
/// ? (192.168.1.23) at (incomplete) on en0 ifscope [ethernet]
/// ```
pub fn parse_arp_an(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once('(')?;
            let (ip, rest) = rest.split_once(')')?;
            let f: Vec<&str> = rest.split_whitespace().collect();
            let at = f.iter().position(|w| *w == "at")?;
            let mac = f.get(at + 1)?.parse().ok()?;
            let dev = f
                .iter()
                .position(|w| *w == "on")
                .and_then(|i| f.get(i + 1).copied());
            entry(IpAddr::V4(ip.parse().ok()?), mac, dev, NeighState::Unknown)
        })
        .collect()
}

/// macOS `ndp -an`:
///
/// ```text
/// Neighbor                        Linklayer Address  Netif Expire    St Flgs Prbs
/// fe80::1%en0                     a4:83:e7:1:2:3       en0 23h59m58s S  R
/// 2001:db8::9                     (incomplete)         en0 expired   N
/// ```
pub fn parse_ndp_an(text: &str) -> Vec<Neighbour> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (addr, zone) = parse_v6(f.first()?)?;
            let mac = f.get(1)?.parse().ok()?;
            let dev = f.get(2).copied().or(zone);
            entry(IpAddr::V6(addr), mac, dev, NeighState::Unknown)
        })
        .collect()
}

// The routing messages' layout on macOS (<net/route.h>, <net/if_dl.h>).
// The macOS glue checks these against the libc crate at compile time.
/// `sizeof(struct rt_msghdr)`.
pub const RT_MSGHDR_LEN: usize = 92;
/// `RTM_VERSION`.
pub const RTM_VERSION: u8 = 5;
const RTM_ADDRS_OFFSET: usize = 12;
const RTM_INDEX_OFFSET: usize = 4;
/// `offsetof(struct rt_msghdr, rtm_rmx.rmx_expire)`.
pub const RTM_EXPIRE_OFFSET: usize = 48;
/// `RTA_DST` and `RTA_GATEWAY`, the first two sockaddrs.
const RTA_DST: i32 = 0x1;
const RTA_GATEWAY: i32 = 0x2;
/// `RTAX_MAX`: how many sockaddrs a message can carry.
const RTAX_MAX: u32 = 8;
pub const AF_INET: u8 = 2;
pub const AF_INET6: u8 = 30;
pub const AF_LINK: u8 = 18;

/// The sockaddrs of a routing message are each padded to 4 bytes.
fn sa_rounded(len: u8) -> usize {
    match len {
        0 => 4,
        n => (usize::from(n) + 3) & !3,
    }
}

/// The address of a `sockaddr_in` or `sockaddr_in6`.
fn sockaddr_ip(sa: &[u8]) -> Option<IpAddr> {
    match *sa.get(1)? {
        AF_INET => {
            let b: [u8; 4] = sa.get(4..8)?.try_into().ok()?;
            Some(IpAddr::V4(Ipv4Addr::from(b)))
        }
        AF_INET6 => {
            let mut b: [u8; 16] = sa.get(8..24)?.try_into().ok()?;
            // The kernel keeps a link-local address's scope (interface
            // index) in bytes 2–3; ndp clears it the same way.
            if b[0] == 0xfe && b[1] & 0xc0 == 0x80 {
                b[2] = 0;
                b[3] = 0;
            }
            Some(IpAddr::V6(Ipv6Addr::from(b)))
        }
        _ => None,
    }
}

/// The interface name and link-layer address of a `sockaddr_dl`.
fn sockaddr_dl(sa: &[u8]) -> Option<(Option<String>, MacAddr)> {
    if *sa.get(1)? != AF_LINK {
        return None;
    }
    let nlen = usize::from(*sa.get(5)?);
    let alen = usize::from(*sa.get(6)?);
    let data = sa.get(8..)?;
    let name = std::str::from_utf8(data.get(..nlen)?)
        .ok()
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let mac = MacAddr::from_slice(data.get(nlen..nlen + alen)?)?;
    Some((name, mac))
}

/// A dump of the routing table with link-layer entries (the result of the
/// sysctl `CTL_NET, PF_ROUTE, 0, AF_INET or AF_INET6, NET_RT_FLAGS,
/// RTF_LLINFO`): a run of `rt_msghdr`, each followed by its sockaddrs. The
/// destination is the neighbour's address and the gateway a `sockaddr_dl`
/// with its MAC; entries with no MAC yet (incomplete) are skipped. The
/// state is the entry's expiry time.
/// `name_of` names an interface by index when the message does not.
pub fn parse_route_dump(buf: &[u8], name_of: impl Fn(u16) -> Option<String>) -> Vec<Neighbour> {
    let mut out = Vec::new();
    let mut rest = buf;
    while rest.len() >= RT_MSGHDR_LEN {
        let msglen = usize::from(u16::from_ne_bytes([rest[0], rest[1]]));
        if msglen < RT_MSGHDR_LEN || msglen > rest.len() {
            break;
        }
        let (msg, next) = rest.split_at(msglen);
        rest = next;
        if msg[2] != RTM_VERSION {
            continue;
        }
        let index = u16::from_ne_bytes([msg[RTM_INDEX_OFFSET], msg[RTM_INDEX_OFFSET + 1]]);
        let addrs = i32::from_ne_bytes(
            msg[RTM_ADDRS_OFFSET..RTM_ADDRS_OFFSET + 4]
                .try_into()
                .unwrap_or_default(),
        );
        let expire = i32::from_ne_bytes(
            msg[RTM_EXPIRE_OFFSET..RTM_EXPIRE_OFFSET + 4]
                .try_into()
                .unwrap_or_default(),
        );
        let mut sas = &msg[RT_MSGHDR_LEN..];
        let (mut dst, mut gateway) = (None, None);
        for bit in 0..RTAX_MAX {
            if addrs & (1 << bit) == 0 {
                continue;
            }
            let Some(&len) = sas.first() else { break };
            let sa = &sas[..usize::from(len).min(sas.len())];
            match 1 << bit {
                RTA_DST => dst = sockaddr_ip(sa),
                RTA_GATEWAY => gateway = sockaddr_dl(sa),
                _ => {}
            }
            sas = sas.get(sa_rounded(len)..).unwrap_or_default();
        }
        if let (Some(addr), Some((name, mac))) = (dst, gateway) {
            let name = name.or_else(|| name_of(index));
            let state = NeighState::Expires(i64::from(expire));
            out.extend(entry(addr, mac, name.as_deref(), state));
        }
    }
    out
}

/// Whether a scan should read the table before it starts, to tell which
/// entries the scan confirmed (see [`attach_neighbours`]): on macOS, whose
/// entries carry no state.
pub const SNAPSHOT_BEFORE: bool = cfg!(target_os = "macos");

/// Reads this machine's IPv4 neighbour table. Gives what it could read; an
/// empty list when the system offers none.
pub fn read_table() -> Vec<Neighbour> {
    #[cfg(target_os = "macos")]
    {
        macos::read_table()
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        match run(
            &["ip", "/usr/sbin/ip", "/sbin/ip", "/bin/ip"],
            &["-4", "neigh", "show"],
        ) {
            Some(text) => parse_ip_neigh(&text),
            None => std::fs::read_to_string("/proc/net/arp")
                .map(|t| parse_proc_net_arp(&t))
                .unwrap_or_default(),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    {
        Vec::new()
    }
}

/// How long a table tool may run before it is stopped.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", target_os = "android")),
    allow(dead_code)
)]
const RUN_DEADLINE: Duration = Duration::from_secs(2);
/// The most output read from it.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", target_os = "android")),
    allow(dead_code)
)]
const RUN_MAX_OUTPUT: u64 = 1 << 20;

/// The output of the first of `programs` that runs and succeeds within
/// [`RUN_DEADLINE`] (stopped when it takes longer); at most
/// [`RUN_MAX_OUTPUT`] bytes of it.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", target_os = "android")),
    allow(dead_code)
)]
pub(crate) fn run(programs: &[&str], args: &[&str]) -> Option<String> {
    programs.iter().find_map(|p| run_one(p, args, RUN_DEADLINE))
}

#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", target_os = "android")),
    allow(dead_code)
)]
fn run_one(program: &str, args: &[&str], deadline: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on a thread so a full pipe cannot stall the deadline; the rest
    // past the cap is drained so the tool can finish.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout).take(RUN_MAX_OUTPUT).read_to_end(&mut buf);
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        buf
    });
    let end = Instant::now() + deadline;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().ok()?;
    status?
        .success()
        .then(|| String::from_utf8_lossy(&out).into_owned())
}

/// The addresses of `after` the scan confirmed are there now: a Linux
/// entry that is `REACHABLE` or `PERMANENT`, or, given the table from
/// before the scan (`before`, as macOS needs), an entry that was not there
/// or incomplete before, has a new MAC, or whose expiry moved forward
/// (the device answered during the scan).
pub fn confirmed(before: Option<&[Neighbour]>, after: &[Neighbour]) -> HashSet<IpAddr> {
    let before: Option<HashMap<IpAddr, &Neighbour>> =
        before.map(|b| b.iter().map(|n| (n.addr, n)).collect());
    after
        .iter()
        .filter(|n| match n.state {
            NeighState::Reachable | NeighState::Permanent => true,
            state => before.as_ref().is_some_and(|b| match b.get(&n.addr) {
                None => true,
                Some(old) => {
                    old.mac != n.mac
                        || matches!((old.state, state),
                            (NeighState::Expires(t0), NeighState::Expires(t1)) if t1 > t0)
                }
            }),
        })
        .map(|n| n.addr)
        .collect()
}

/// Whether an address of `targets` that is not among `known` (the devices
/// that answered) has an entry Linux is still confirming (`DELAY`,
/// `PROBE`), so reading again shortly may show it confirmed.
pub fn pending_confirmation(
    table: &[Neighbour],
    targets: &HashSet<Ipv4Addr>,
    known: &HashSet<Ipv4Addr>,
) -> bool {
    table.iter().any(|n| {
        n.state == NeighState::Checking
            && matches!(n.addr, IpAddr::V4(a) if targets.contains(&a) && !known.contains(&a))
    })
}

/// How often [`settle`] reads the table again.
const SETTLE_STEP: Duration = Duration::from_millis(500);

/// While [`pending_confirmation`] holds, reads the table again with `read`
/// (off the async threads) every half second, for at most `max_wait`.
/// Gives the last table read.
pub async fn settle<R>(
    mut table: Vec<Neighbour>,
    read: R,
    targets: &HashSet<Ipv4Addr>,
    known: &HashSet<Ipv4Addr>,
    max_wait: Duration,
) -> Vec<Neighbour>
where
    R: Fn() -> Vec<Neighbour> + Clone + Send + 'static,
{
    let end = Instant::now() + max_wait;
    while pending_confirmation(&table, targets, known) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        tokio::time::sleep(left.min(SETTLE_STEP)).await;
        match tokio::task::spawn_blocking(read.clone()).await {
            Ok(t) => table = t,
            Err(_) => break,
        }
    }
    table
}

/// One MAC answering for more addresses of the scan than this is taken for
/// a router answering for others (proxy ARP), not devices.
const PROXY_ARP_LIMIT: usize = 4;

/// Adds MAC addresses and manufacturers from the table read after the scan
/// (`after`) to `devices`, for addresses on a directly attached subnet (one
/// of `ifaces`); devices reached through a router keep none, since the
/// table only holds the router's MAC for them.
///
/// Addresses of `targets` on such a subnet that answered neither ping nor a
/// port are added as devices ("ARP only") when the scan confirmed their
/// entry (see [`confirmed`]; `before` is the table from before the scan,
/// where the system gives no state), unless their MAC answers for more than
/// [`PROXY_ARP_LIMIT`] of the targets. `devices` ends up sorted by address.
pub fn attach_neighbours(
    devices: &mut Vec<Device>,
    before: Option<&[Neighbour]>,
    after: &[Neighbour],
    targets: &[Ipv4Addr],
    ifaces: &[Interface],
) {
    let direct = |a: Ipv4Addr| ifaces.iter().any(|i| i.network.contains(a));
    let mut macs: HashMap<Ipv4Addr, MacAddr> = HashMap::new();
    for n in after {
        if let IpAddr::V4(a) = n.addr
            && direct(a)
        {
            macs.entry(a).or_insert(n.mac);
        }
    }
    if macs.is_empty() {
        return;
    }
    for d in devices.iter_mut() {
        if let Some(&mac) = macs.get(&d.addr) {
            d.mac = Some(mac);
            d.mac_source = Some(crate::MacSource::Neighbour);
            d.vendor = vendor_of(mac);
        }
    }
    let targets: HashSet<Ipv4Addr> = targets.iter().copied().collect();
    let mut per_mac: HashMap<MacAddr, usize> = HashMap::new();
    for (a, mac) in &macs {
        if targets.contains(a) {
            *per_mac.entry(*mac).or_default() += 1;
        }
    }
    let fresh = confirmed(before, after);
    let known: HashSet<Ipv4Addr> = devices.iter().map(|d| d.addr).collect();
    for (&addr, &mac) in &macs {
        if !targets.contains(&addr)
            || known.contains(&addr)
            || !fresh.contains(&IpAddr::V4(addr))
            || per_mac.get(&mac).copied().unwrap_or(0) > PROXY_ARP_LIMIT
        {
            continue;
        }
        devices.push(Device {
            mac: Some(mac),
            mac_source: Some(crate::MacSource::Neighbour),
            vendor: vendor_of(mac),
            arp_only: true,
            ..Device::new(addr)
        });
    }
    devices.sort_by_key(|d| d.addr);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tools_are_stopped_and_capped() {
        let start = Instant::now();
        assert_eq!(run_one("sleep", &["10"], Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_secs(3));
        // Endless output: read up to the cap, the rest drained until the
        // deadline stops the tool.
        assert_eq!(run_one("yes", &[], Duration::from_millis(300)), None);
        let out = run_one(
            "head",
            &["-c", "3000000", "/dev/zero"],
            Duration::from_secs(5),
        );
        assert_eq!(out.map(|o| o.len() as u64), Some(RUN_MAX_OUTPUT));
        assert_eq!(
            run_one("echo", &["hi"], RUN_DEADLINE).as_deref(),
            Some("hi\n")
        );
        assert_eq!(run_one("/no/such/tool", &[], RUN_DEADLINE), None);
    }
}
