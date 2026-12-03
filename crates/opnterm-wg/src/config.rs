// SPDX-License-Identifier: GPL-3.0-or-later
//! `wg-quick` configuration files: what routers and `wg-easy` hand out for
//! a client, and what OpnTerm writes back.
//!
//! Only the keys that describe the tunnel are read: `[Interface]`
//! PrivateKey, Address, DNS and MTU, and one `[Peer]` with PublicKey,
//! PresharedKey, Endpoint, AllowedIPs and PersistentKeepalive. Everything
//! else (`PostUp`, `Table`, `FwMark`, `ListenPort`, ...) is listed in
//! [`WgConf::ignored`] for the app to show, and never acted on: OpnTerm
//! runs no command from a file and changes no route.

use std::net::IpAddr;

use opnterm_core::ids::{NetworkId, WorkspaceId};
use opnterm_core::network::{
    DEFAULT_KEEPALIVE, DEFAULT_MTU, IpNet, Network, NetworkKey, Peer, UseNetwork,
};
use opnterm_core::secret::Secret;
use zeroize::Zeroizing;

use crate::keys;

/// The largest file read. Real ones are well under 1 KiB.
pub const MAX_CONF_BYTES: usize = 64 * 1024;
/// The MTUs accepted (1280 is the least IPv6 allows).
pub const MTU_RANGE: std::ops::RangeInclusive<u16> = 1280..=9000;

/// A parsed configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WgConf {
    /// The private key in the file, if any. It is used on this device
    /// only; without one the device makes its own.
    pub private_key: Option<Secret>,
    pub addresses: Vec<IpNet>,
    pub dns: Vec<IpAddr>,
    pub mtu: u16,
    pub peer: ConfPeer,
    /// What was in the file but is not used, in file order.
    pub ignored: Vec<Ignored>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfPeer {
    pub public_key: String,
    pub preshared_key: Option<Secret>,
    pub endpoint: String,
    pub allowed_ips: Vec<IpNet>,
    pub persistent_keepalive: Option<u16>,
}

/// A line that was read but is not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ignored {
    /// 1-based.
    pub line: usize,
    /// The key as written (`PostUp`), or `DNS` for a search domain.
    pub key: String,
    /// Shown after the key, e.g. the search domain. Never a command.
    pub detail: Option<String>,
}

impl std::fmt::Display for Ignored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.detail {
            Some(d) => write!(f, "{} {d} (line {}): not used", self.key, self.line),
            None => write!(f, "{} (line {}): not used", self.key, self.line),
        }
    }
}

/// Why a file could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfError {
    TooLarge,
    /// Something on a line (1-based) is wrong.
    Line(usize, String),
    /// A required key is missing (`[Peer] Endpoint`).
    Missing(&'static str),
    /// More than one `[Peer]`; this version uses one.
    PeerCount(usize),
}

impl std::fmt::Display for ConfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(
                f,
                "the file is larger than {} KiB, so it is not a WireGuard configuration",
                MAX_CONF_BYTES / 1024
            ),
            Self::Line(n, why) => write!(f, "line {n}: {why}"),
            Self::Missing(what) => write!(f, "the file has no {what}"),
            Self::PeerCount(0) => f.write_str("the file has no [Peer] section"),
            Self::PeerCount(n) => write!(
                f,
                "the file has {n} [Peer] sections; OpnTerm uses one (the endpoint to connect to)"
            ),
        }
    }
}

impl std::error::Error for ConfError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Interface,
    Peer,
}

#[derive(Default)]
struct PeerDraft {
    public_key: Option<String>,
    preshared_key: Option<Secret>,
    endpoint: Option<String>,
    allowed_ips: Vec<IpNet>,
    keepalive: Option<Option<u16>>,
}

/// Reads a `wg-quick` configuration.
pub fn parse(text: &str) -> Result<WgConf, ConfError> {
    if text.len() > MAX_CONF_BYTES {
        return Err(ConfError::TooLarge);
    }
    let mut section = Section::None;
    let mut private_key: Option<Secret> = None;
    let mut addresses = Vec::new();
    let mut dns = Vec::new();
    let mut mtu: Option<u16> = None;
    let mut interfaces = 0;
    let mut peers: Vec<PeerDraft> = Vec::new();
    let mut ignored = Vec::new();

    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let bad = |why: String| ConfError::Line(n, why);
        // `#` starts a comment anywhere, as in wg-quick. A key never holds
        // one (base64 has no `#`), and a command is not read anyway.
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = match name.trim().to_ascii_lowercase().as_str() {
                "interface" => {
                    interfaces += 1;
                    if interfaces > 1 {
                        return Err(bad("a second [Interface] section".into()));
                    }
                    Section::Interface
                }
                "peer" => {
                    peers.push(PeerDraft::default());
                    Section::Peer
                }
                other => return Err(bad(format!("unknown section [{other}]"))),
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(bad("expected Key = Value".into()));
        };
        let (key, value) = (key.trim(), value.trim());
        let lower = key.to_ascii_lowercase();
        let ignore = |ignored: &mut Vec<Ignored>| {
            ignored.push(Ignored {
                line: n,
                key: key.to_string(),
                detail: None,
            })
        };
        match section {
            Section::None => return Err(bad("a setting before [Interface] or [Peer]".into())),
            Section::Interface => match lower.as_str() {
                "privatekey" => {
                    once(private_key.is_some(), key).map_err(bad)?;
                    keys::decode(value).map_err(|e| bad(format!("PrivateKey: {e}")))?;
                    private_key = Some(Secret::from(value));
                }
                "address" => addresses.extend(nets(value, key).map_err(bad)?),
                "dns" => {
                    for item in list(value) {
                        match item.parse::<IpAddr>() {
                            Ok(a) => dns.push(a),
                            // A search domain: names are looked up in full.
                            Err(_) => ignored.push(Ignored {
                                line: n,
                                key: key.to_string(),
                                detail: Some(format!("search domain {}", printable(item))),
                            }),
                        }
                    }
                }
                "mtu" => {
                    once(mtu.is_some(), key).map_err(bad)?;
                    let v: u16 = value
                        .parse()
                        .ok()
                        .filter(|v| MTU_RANGE.contains(v))
                        .ok_or_else(|| {
                            bad(format!(
                                "MTU must be a number from {} to {}",
                                MTU_RANGE.start(),
                                MTU_RANGE.end()
                            ))
                        })?;
                    mtu = Some(v);
                }
                _ => ignore(&mut ignored),
            },
            Section::Peer => {
                let p = peers.last_mut().expect("a [Peer] line was seen");
                match lower.as_str() {
                    "publickey" => {
                        once(p.public_key.is_some(), key).map_err(bad)?;
                        keys::decode(value).map_err(|e| bad(format!("PublicKey: {e}")))?;
                        p.public_key = Some(value.to_string());
                    }
                    "presharedkey" => {
                        once(p.preshared_key.is_some(), key).map_err(bad)?;
                        keys::decode(value).map_err(|e| bad(format!("PresharedKey: {e}")))?;
                        p.preshared_key = Some(Secret::from(value));
                    }
                    "endpoint" => {
                        once(p.endpoint.is_some(), key).map_err(bad)?;
                        check_endpoint(value).map_err(|e| bad(format!("Endpoint: {e}")))?;
                        p.endpoint = Some(value.to_string());
                    }
                    "allowedips" => p.allowed_ips.extend(nets(value, key).map_err(bad)?),
                    "persistentkeepalive" => {
                        once(p.keepalive.is_some(), key).map_err(bad)?;
                        let v = if value.eq_ignore_ascii_case("off") {
                            0
                        } else {
                            value.parse::<u16>().map_err(|_| {
                                bad("PersistentKeepalive must be a number of seconds or off".into())
                            })?
                        };
                        p.keepalive = Some((v != 0).then_some(v));
                    }
                    _ => ignore(&mut ignored),
                }
            }
        }
    }

    if interfaces == 0 {
        return Err(ConfError::Missing("[Interface] section"));
    }
    if peers.len() != 1 {
        return Err(ConfError::PeerCount(peers.len()));
    }
    if addresses.is_empty() {
        return Err(ConfError::Missing("[Interface] Address"));
    }
    let p = peers.pop().expect("one peer");
    if p.allowed_ips.is_empty() {
        return Err(ConfError::Missing("[Peer] AllowedIPs"));
    }
    Ok(WgConf {
        private_key,
        addresses,
        dns,
        mtu: mtu.unwrap_or(DEFAULT_MTU),
        peer: ConfPeer {
            public_key: p.public_key.ok_or(ConfError::Missing("[Peer] PublicKey"))?,
            preshared_key: p.preshared_key,
            endpoint: p.endpoint.ok_or(ConfError::Missing("[Peer] Endpoint"))?,
            allowed_ips: p.allowed_ips,
            persistent_keepalive: p.keepalive.unwrap_or(Some(DEFAULT_KEEPALIVE)),
        },
        ignored,
    })
}

fn once(seen: bool, key: &str) -> Result<(), String> {
    if seen {
        Err(format!("{key} is set twice"))
    } else {
        Ok(())
    }
}

fn list(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// `10.0.0.2/32, fd00::2` (a bare address is one host). `AllowedIPs =
/// 192.168.1.5/24` means the whole /24, so allowed ranges drop host bits;
/// an `Address` keeps them (it is this device's address).
fn nets(value: &str, key: &str) -> Result<Vec<IpNet>, String> {
    let range = key.eq_ignore_ascii_case("allowedips");
    list(value)
        .map(|item| {
            item.parse::<IpNet>()
                .or_else(|_| item.parse::<IpAddr>().map(IpNet::from))
                .map(|n| if range { n.trunc() } else { n })
                .map_err(|_| format!("{key}: {} is not an address", printable(item)))
        })
        .collect()
}

/// `host:port` or `[v6]:port`, with a port from 1 to 65535.
pub fn check_endpoint(value: &str) -> Result<(), String> {
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        let (h, p) = rest
            .split_once("]:")
            .ok_or("an IPv6 endpoint is written [address]:port")?;
        h.parse::<std::net::Ipv6Addr>()
            .map_err(|_| format!("{} is not an IPv6 address", printable(h)))?;
        (h, p)
    } else {
        let (h, p) = value
            .rsplit_once(':')
            .ok_or("no port (it is written host:port)")?;
        if h.contains(':') {
            return Err("an IPv6 endpoint is written [address]:port".into());
        }
        (h, p)
    };
    let ok_host = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    if !ok_host {
        return Err(format!("{} is not a host name", printable(host)));
    }
    match port.parse::<u16>() {
        Ok(p) if p > 0 => Ok(()),
        _ => Err(format!("{} is not a port", printable(port))),
    }
}

/// Text from a file for a message: no control characters, not too long.
fn printable(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(64).collect()
}

impl WgConf {
    /// The network and, when the file had a private key, this device's key
    /// for it.
    pub fn into_network(self, workspace: WorkspaceId, name: &str) -> (Network, Option<NetworkKey>) {
        let network = Network {
            id: NetworkId::new(),
            workspace,
            name: name.trim().to_string(),
            addresses: self.addresses,
            dns: self.dns,
            mtu: self.mtu,
            peer: Peer {
                public_key: self.peer.public_key,
                endpoint: self.peer.endpoint,
                allowed_ips: self.peer.allowed_ips,
                persistent_keepalive: self.peer.persistent_keepalive,
            },
            use_when: UseNetwork::default(),
        };
        let key = self.private_key.map(|private_key| NetworkKey {
            network: network.id,
            private_key,
            preshared_key: self.peer.preshared_key,
        });
        (network, key)
    }
}

fn join<T: std::fmt::Display>(items: &[T]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A `wg-quick` file for `network`. With `key` it holds this device's
/// private key, so it is returned as a [`Zeroizing`] string.
pub fn write(network: &Network, key: Option<&NetworkKey>) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::new());
    let mut line = |s: &str| {
        out.push_str(s);
        out.push('\n');
    };
    line(&format!("# {}", printable(&network.name)));
    line("[Interface]");
    if let Some(k) = key {
        line(&format!("PrivateKey = {}", k.private_key.expose()));
    }
    line(&format!("Address = {}", join(&network.addresses)));
    if !network.dns.is_empty() {
        line(&format!("DNS = {}", join(&network.dns)));
    }
    line(&format!("MTU = {}", network.mtu));
    line("");
    line("[Peer]");
    line(&format!("PublicKey = {}", network.peer.public_key));
    if let Some(psk) = key.and_then(|k| k.preshared_key.as_ref()) {
        line(&format!("PresharedKey = {}", psk.expose()));
    }
    line(&format!("Endpoint = {}", network.peer.endpoint));
    line(&format!("AllowedIPs = {}", join(&network.peer.allowed_ips)));
    match network.peer.persistent_keepalive {
        Some(s) => line(&format!("PersistentKeepalive = {s}")),
        // Written out: a file without the key means the default.
        None => line("PersistentKeepalive = off"),
    }
    out
}
