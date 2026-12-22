// SPDX-License-Identifier: AGPL-3.0-or-later
//! Configuration from the environment.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use std::net::IpAddr;
use std::path::PathBuf;
use zeroize::Zeroizing;

pub const DEFAULT_PORT: u16 = 8740;
pub const DEFAULT_DATA: &str = "/data";
/// The local backup folder inside the container (a bind mount of
/// `OPNTERM_BACKUP_DIR` on the host, see compose.yml).
pub const DEFAULT_BACKUP_DIR: &str = "/backups";
/// Where the image keeps the browser client's files (`OPNTERM_WEB_DIR`).
pub const DEFAULT_WEB_DIR: &str = "/usr/share/opnterm-server/web";
pub const DB_FILE: &str = "opnterm-server.db";
const MIN_SECRET_LEN: usize = 32;

pub struct Config {
    /// Absolute http(s) URL without a trailing slash.
    pub public_url: String,
    pub port: u16,
    pub data_dir: PathBuf,
    /// Raw server secret (≥ 32 bytes). Never logged.
    pub secret_key: Zeroizing<Vec<u8>>,
    pub trusted_proxies: Vec<Cidr>,
    pub sync_quota: SyncQuota,
    pub backup_dir: PathBuf,
    /// The browser client's files. Served at `/app/` when the folder holds an
    /// `index.html` and an admin turned the web client on.
    pub web_dir: PathBuf,
    /// The connection relay for the web client (`OPNTERM_RELAY_*`).
    pub relay: RelayConfig,
    /// Limits of sessions running on the server (`OPNTERM_SESSIONS_*`).
    pub sessions: SessionsConfig,
    /// Debug builds only (`OPNTERM_TEST_SFTP_KEY`): an OpenSSH private key
    /// file the server uses for SFTP backups instead of its own key.
    pub test_sftp_key: Option<PathBuf>,
    /// Debug builds only (`OPNTERM_TEST_RELEASES_URL`): where the update
    /// check asks for the newest release instead of GitHub.
    pub test_releases_url: Option<String>,
    /// Debug builds only (`OPNTERM_TEST_DOWNLOAD_BASE` and
    /// `OPNTERM_TEST_RELEASE_KEY`): where an update downloads a release's
    /// signed image manifest, and the public key it is checked against,
    /// instead of GitHub and the release key.
    pub test_release_files: Option<(String, String)>,
    /// The private sessions key for server sessions (`OPNTERM_SESSIONS_KEY`,
    /// or a file named by `OPNTERM_SESSIONS_KEY_FILE`). Kept apart from the
    /// database and never put in backups, so a stolen backup can't open what
    /// apps sealed to it. Required: the server opens workspaces with it.
    pub sessions_key: Zeroizing<[u8; 32]>,
    /// `OPNTERM_SESSIONS_KEY_PREVIOUS`: the sessions key before a change.
    /// At start, what is kept sealed to it is sealed again to the new key;
    /// remove the line afterwards.
    pub sessions_key_previous: Option<Zeroizing<[u8; 32]>>,
    /// `OPNTERM_BIND`: the address to listen on (all of them by default;
    /// `127.0.0.1` behind a proxy on the same machine, as with host
    /// networking).
    pub bind: IpAddr,
    /// Network discovery (`OPNTERM_DISCOVERY*`).
    pub discovery: DiscoveryConfig,
}

/// Network discovery's limits and how the server is connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryConfig {
    /// `OPNTERM_DISCOVERY`: `false` turns discovery off whatever the admin
    /// settings say.
    pub enabled: bool,
    /// `OPNTERM_DISCOVERY_NETWORK`: `bridge` (Docker's default) or `host`
    /// (host networking: the server sees the machine's networks).
    pub network: opnterm_proto::discovery::NetworkMode,
    /// `OPNTERM_DISCOVERY_MAX_ADDRESSES`: the most addresses one scan covers.
    pub max_addresses: u32,
    /// `OPNTERM_DISCOVERY_CAPTURE`: run the passive ARP and DHCP capture
    /// (host networking, and the capture helper needs `NET_RAW`).
    pub capture: bool,
    /// Debug builds only (`OPNTERM_TEST_DISCOVERY_ROUTERS=<ip>,<ip>`): the
    /// gateways "Ask the router" uses instead of the machine's own, so a
    /// test never sends SNMP to a real router.
    pub test_routers: Option<Vec<std::net::Ipv4Addr>>,
    /// Debug builds only (`OPNTERM_TEST_DISCOVERY_SNMP_PORT`): the port
    /// SNMP goes to instead of 161 (a test agent's own).
    pub test_snmp_port: Option<u16>,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        DiscoveryConfig {
            enabled: true,
            network: opnterm_proto::discovery::NetworkMode::Bridge,
            max_addresses: 1024,
            capture: false,
            test_routers: None,
            test_snmp_port: None,
        }
    }
}

/// Debug builds only: the test seams for "Ask the router".
#[cfg(debug_assertions)]
fn test_asking(
    get: &impl Fn(&str) -> Option<String>,
) -> Result<(Option<Vec<std::net::Ipv4Addr>>, Option<u16>), String> {
    let routers = match get("OPNTERM_TEST_DISCOVERY_ROUTERS") {
        None => None,
        Some(v) => Some(
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    s.parse().map_err(|_| {
                        format!("OPNTERM_TEST_DISCOVERY_ROUTERS must be addresses, got {v:?}")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    let port =
        match get("OPNTERM_TEST_DISCOVERY_SNMP_PORT") {
            None => None,
            Some(v) => Some(v.trim().parse().map_err(|_| {
                format!("OPNTERM_TEST_DISCOVERY_SNMP_PORT must be a port, got {v:?}")
            })?),
        };
    Ok((routers, port))
}

#[cfg(not(debug_assertions))]
fn test_asking(
    _get: &impl Fn(&str) -> Option<String>,
) -> Result<(Option<Vec<std::net::Ipv4Addr>>, Option<u16>), String> {
    Ok((None, None))
}

/// `true`/`false` (and 1/0, yes/no, on/off); `None` when not set.
fn flag(get: &impl Fn(&str) -> Option<String>, k: &str) -> Result<Option<bool>, String> {
    match get(k).map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(None),
        Some(v) if v.is_empty() => Ok(None),
        Some(v) if ["1", "true", "yes", "on"].contains(&v.as_str()) => Ok(Some(true)),
        Some(v) if ["0", "false", "no", "off"].contains(&v.as_str()) => Ok(Some(false)),
        Some(v) => Err(format!("{k} must be true or false, got {v:?}")),
    }
}

impl DiscoveryConfig {
    fn from_vars(get: &impl Fn(&str) -> Option<String>) -> Result<DiscoveryConfig, String> {
        use opnterm_proto::discovery::NetworkMode;
        let d = DiscoveryConfig::default();
        let network = match get("OPNTERM_DISCOVERY_NETWORK")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("") | Some("bridge") => NetworkMode::Bridge,
            Some("host") => NetworkMode::Host,
            Some(v) => {
                return Err(format!(
                    "OPNTERM_DISCOVERY_NETWORK must be bridge or host, got {v:?}"
                ));
            }
        };
        let max = opnterm_discovery::discovery::MAX_TARGETS as u32;
        let max_addresses = match get("OPNTERM_DISCOVERY_MAX_ADDRESSES").filter(|s| !s.trim().is_empty()) {
            None => d.max_addresses,
            Some(v) => v
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=max).contains(n))
                .ok_or_else(|| {
                    format!(
                        "OPNTERM_DISCOVERY_MAX_ADDRESSES must be a whole number from 1 to {max}, got {v:?}"
                    )
                })?,
        };
        let (test_routers, test_snmp_port) = test_asking(get)?;
        Ok(DiscoveryConfig {
            enabled: flag(get, "OPNTERM_DISCOVERY")?.unwrap_or(d.enabled),
            network,
            max_addresses,
            capture: flag(get, "OPNTERM_DISCOVERY_CAPTURE")?.unwrap_or(d.capture),
            test_routers,
            test_snmp_port,
        })
    }
}

/// Per-account limits of item sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncQuota {
    /// Live (not deleted) items.
    pub max_items: u64,
    /// Ciphertext bytes of all stored items, deletion markers included.
    pub max_bytes: u64,
}

impl Default for SyncQuota {
    fn default() -> Self {
        Self {
            max_items: 50_000,
            max_bytes: 200 * 1024 * 1024,
        }
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("public_url", &self.public_url)
            .field("port", &self.port)
            .field("data_dir", &self.data_dir)
            .field("secret_key", &"<redacted>")
            .field("trusted_proxies", &self.trusted_proxies)
            .field("sync_quota", &self.sync_quota)
            .field("backup_dir", &self.backup_dir)
            .field("web_dir", &self.web_dir)
            .field("relay", &self.relay)
            .field("sessions", &self.sessions)
            .field("sessions_key", &"<redacted>")
            .field(
                "sessions_key_previous",
                &self.sessions_key_previous.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl Config {
    pub fn from_env() -> Result<Config, String> {
        Self::from_vars(|k| std::env::var(k).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let public_url = parse_public_url(get("OPNTERM_PUBLIC_URL").as_deref())?;
        let port = match get("OPNTERM_PORT").filter(|s| !s.trim().is_empty()) {
            None => DEFAULT_PORT,
            Some(s) => s
                .trim()
                .parse::<u16>()
                .map_err(|_| format!("OPNTERM_PORT must be a port number (0-65535), got {s:?}"))?,
        };
        let data_dir = PathBuf::from(
            get("OPNTERM_DATA")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_DATA.into()),
        );
        let secret_key = parse_secret(get("OPNTERM_SECRET_KEY").as_deref())?;
        let sessions_key = sessions_key(&get)?;
        let sessions_key_previous =
            match get("OPNTERM_SESSIONS_KEY_PREVIOUS").filter(|s| !s.trim().is_empty()) {
                None => None,
                Some(v) => {
                    let previous = key32(&v).map_err(|_| {
                        SESSIONS_KEY_HELP
                            .replace("OPNTERM_SESSIONS_KEY", "OPNTERM_SESSIONS_KEY_PREVIOUS")
                    })?;
                    Some(previous)
                }
            };
        if sessions_key.as_slice() == secret_key.as_slice() {
            return Err(
                "OPNTERM_SESSIONS_KEY must not be the same as OPNTERM_SECRET_KEY: \
                        backups hold the secret key, and the sessions key must stay out of them"
                    .into(),
            );
        }
        let discovery = DiscoveryConfig::from_vars(&get)?;
        let bind = match get("OPNTERM_BIND").filter(|s| !s.trim().is_empty()) {
            None => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            Some(v) => v.trim().parse::<IpAddr>().map_err(|_| {
                format!("OPNTERM_BIND must be an IP address such as 127.0.0.1, got {v:?}")
            })?,
        };
        let trusted_proxies = match get("OPNTERM_TRUSTED_PROXIES") {
            None => default_trusted_proxies(),
            Some(s) => parse_cidr_list("OPNTERM_TRUSTED_PROXIES", &s)?,
        };
        Ok(Config {
            public_url,
            port,
            data_dir,
            secret_key,
            trusted_proxies,
            sync_quota: sync_quota(&get)?,
            backup_dir: PathBuf::from(
                get("OPNTERM_BACKUP_DIR")
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_BACKUP_DIR.into()),
            ),
            web_dir: PathBuf::from(
                get("OPNTERM_WEB_DIR")
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_WEB_DIR.into()),
            ),
            relay: RelayConfig {
                host_network: discovery.network == opnterm_proto::discovery::NetworkMode::Host,
                ..RelayConfig::from_vars(&get)?
            },
            sessions: SessionsConfig::from_vars(&get)?,
            test_sftp_key: test_sftp_key(&get),
            test_releases_url: test_releases_url(&get),
            test_release_files: test_release_files(&get),
            sessions_key,
            sessions_key_previous,
            bind,
            discovery,
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE)
    }
}

fn parse_public_url(v: Option<&str>) -> Result<String, String> {
    const HELP: &str = "OPNTERM_PUBLIC_URL must be the absolute http(s) URL of this server, e.g. https://opnterm.example.net";
    let v = v.map(str::trim).filter(|s| !s.is_empty()).ok_or(HELP)?;
    let rest = v
        .strip_prefix("https://")
        .or_else(|| v.strip_prefix("http://"))
        .ok_or(HELP)?;
    let host = rest.split('/').next().unwrap_or("");
    let bad_char = |c: char| c.is_whitespace() || c.is_control() || "\"'<>\\`{}|^#?".contains(c);
    if host.is_empty() || host.contains('@') || v.chars().any(bad_char) {
        return Err(HELP.into());
    }
    Ok(v.trim_end_matches('/').to_string())
}

/// Debug builds only (tests): `OPNTERM_TEST_SYNC_QUOTA=<items>,<bytes>`
/// lowers the per-account quota. Release builds always use the defaults.
#[cfg(debug_assertions)]
fn sync_quota(get: &impl Fn(&str) -> Option<String>) -> Result<SyncQuota, String> {
    let Some(v) = get("OPNTERM_TEST_SYNC_QUOTA") else {
        return Ok(SyncQuota::default());
    };
    let bad = || format!("OPNTERM_TEST_SYNC_QUOTA must be <items>,<bytes>, got {v:?}");
    let (items, bytes) = v.split_once(',').ok_or_else(bad)?;
    Ok(SyncQuota {
        max_items: items.trim().parse().map_err(|_| bad())?,
        max_bytes: bytes.trim().parse().map_err(|_| bad())?,
    })
}

#[cfg(debug_assertions)]
fn test_sftp_key(get: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    get("OPNTERM_TEST_SFTP_KEY").map(PathBuf::from)
}

#[cfg(not(debug_assertions))]
fn test_sftp_key(_get: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    None
}

#[cfg(debug_assertions)]
fn test_releases_url(get: &impl Fn(&str) -> Option<String>) -> Option<String> {
    get("OPNTERM_TEST_RELEASES_URL")
}

#[cfg(not(debug_assertions))]
fn test_releases_url(_get: &impl Fn(&str) -> Option<String>) -> Option<String> {
    None
}

#[cfg(debug_assertions)]
fn test_release_files(get: &impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    Some((
        get("OPNTERM_TEST_DOWNLOAD_BASE")?,
        get("OPNTERM_TEST_RELEASE_KEY")?,
    ))
}

#[cfg(not(debug_assertions))]
fn test_release_files(_get: &impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    None
}

#[cfg(not(debug_assertions))]
fn sync_quota(_get: &impl Fn(&str) -> Option<String>) -> Result<SyncQuota, String> {
    Ok(SyncQuota::default())
}

const SESSIONS_KEY_MISSING: &str = "OPNTERM_SESSIONS_KEY is required. Make one with: \
     openssl rand -base64 32, and put it in .env (deploy/install.sh does this for new \
     installs).";

const SESSIONS_KEY_HELP: &str = "OPNTERM_SESSIONS_KEY must be base64 of exactly 32 random \
     bytes (generate one with: openssl rand -base64 32)";

/// `OPNTERM_SESSIONS_KEY`, or the first line of the file
/// `OPNTERM_SESSIONS_KEY_FILE` names (a Docker secret, say).
fn sessions_key(get: &impl Fn(&str) -> Option<String>) -> Result<Zeroizing<[u8; 32]>, String> {
    let text = match (
        get("OPNTERM_SESSIONS_KEY").filter(|s| !s.trim().is_empty()),
        get("OPNTERM_SESSIONS_KEY_FILE").filter(|s| !s.trim().is_empty()),
    ) {
        (Some(_), Some(_)) => {
            return Err("set OPNTERM_SESSIONS_KEY or OPNTERM_SESSIONS_KEY_FILE, not both".into());
        }
        (Some(v), None) => Zeroizing::new(v),
        (None, Some(path)) => Zeroizing::new(
            std::fs::read_to_string(path.trim())
                .map_err(|e| format!("cannot read OPNTERM_SESSIONS_KEY_FILE {path:?}: {e}"))?,
        ),
        (None, None) => return Err(SESSIONS_KEY_MISSING.into()),
    };
    let line = text.lines().next().unwrap_or("").trim();
    key32(line)
}

/// 32 bytes of base64.
fn key32(line: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let bytes = Zeroizing::new(
        [URL_SAFE_NO_PAD, URL_SAFE, STANDARD, STANDARD_NO_PAD]
            .iter()
            .find_map(|e| e.decode(line.trim().as_bytes()).ok())
            .ok_or(SESSIONS_KEY_HELP)?,
    );
    let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| SESSIONS_KEY_HELP)?;
    Ok(Zeroizing::new(key))
}

pub(crate) fn parse_secret(v: Option<&str>) -> Result<Zeroizing<Vec<u8>>, String> {
    const HELP: &str = "OPNTERM_SECRET_KEY must be base64 of at least 32 random bytes \
         (generate one with: openssl rand -base64 32)";
    let v = v.map(str::trim).filter(|s| !s.is_empty()).ok_or(HELP)?;
    let bytes = [URL_SAFE_NO_PAD, URL_SAFE, STANDARD, STANDARD_NO_PAD]
        .iter()
        .find_map(|e| e.decode(v.as_bytes()).ok())
        .map(Zeroizing::new)
        .ok_or(HELP)?;
    if bytes.len() < MIN_SECRET_LEN {
        return Err(HELP.into());
    }
    Ok(bytes)
}

/// An IP network in CIDR notation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> Option<Cidr> {
        let s = s.trim();
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.parse().ok()?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            None => max,
            Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max)?,
        };
        Some(Cidr { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        match (self.addr, ip) {
            (IpAddr::V4(n), IpAddr::V4(i)) => {
                let mask = u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0);
                u32::from(n) & mask == u32::from(i) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(i)) => {
                let mask = u128::MAX.checked_shl(128 - self.prefix as u32).unwrap_or(0);
                u128::from(n) & mask == u128::from(i) & mask
            }
            _ => false,
        }
    }
}

pub fn default_trusted_proxies() -> Vec<Cidr> {
    [
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "127.0.0.0/8",
        "fc00::/7",
        "::1/128",
    ]
    .iter()
    .map(|s| Cidr::parse(s).expect("valid default CIDR"))
    .collect()
}

fn parse_cidr_list(name: &str, s: &str) -> Result<Vec<Cidr>, String> {
    s.split([',', ' '])
        .filter(|p| !p.trim().is_empty())
        .map(|p| Cidr::parse(p).ok_or_else(|| format!("{name}: {p:?} is not an IP or CIDR")))
        .collect()
}

/// Limits of the sessions the server runs (server sessions). Where they
/// may connect is the relay's policy ([`RelayConfig`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionsConfig {
    /// `OPNTERM_SESSIONS_MAX_PER_USER`: sessions running per account.
    pub max_per_user: usize,
    /// `OPNTERM_SESSIONS_MAX_TOTAL`: sessions running on the whole server.
    pub max_total: usize,
    /// `OPNTERM_SESSIONS_IDLE_HOURS`: a terminal nobody has attached to for
    /// this long ends.
    pub idle_secs: u64,
    /// `OPNTERM_SESSIONS_IDLE_TMUX_HOURS`: the same for one that runs tmux.
    pub idle_tmux_secs: u64,
    /// `OPNTERM_SESSIONS_SCROLLBACK`: lines of scrollback kept per terminal.
    pub scrollback: usize,
    /// `OPNTERM_TUNNELS_PORTS`: the ports tunnels listen on (level 2), on
    /// every interface of the container, so the Docker network only.
    pub tunnel_ports: (u16, u16),
    /// `OPNTERM_TUNNELS_PUBLISHED_PORTS`: the ports an admin may publish
    /// tunnels on; compose maps them to the server's host. None: off.
    pub published_ports: Option<(u16, u16)>,
    /// `OPNTERM_TUNNELS_LOOPBACK_ONLY`: tunnels listen on 127.0.0.1 only
    /// (a server run outside Docker).
    pub tunnels_loopback: bool,
}

impl Default for SessionsConfig {
    fn default() -> Self {
        SessionsConfig {
            max_per_user: 20,
            max_total: 200,
            idle_secs: 8 * 60 * 60,
            idle_tmux_secs: 24 * 60 * 60,
            scrollback: 2000,
            tunnel_ports: (20000, 20999),
            published_ports: None,
            tunnels_loopback: false,
        }
    }
}

/// One range like `9000-9019` (or a single port).
fn port_range(name: &str, s: &str) -> Result<(u16, u16), String> {
    let bad = || format!("{name}: {s:?} is not a port or a range like 9000-9019");
    let num = |n: &str| {
        n.trim()
            .parse::<u16>()
            .ok()
            .filter(|n| *n >= 1024)
            .ok_or_else(bad)
    };
    let (a, b) = match s.trim().split_once('-') {
        Some((a, b)) => (num(a)?, num(b)?),
        None => {
            let p = num(s)?;
            (p, p)
        }
    };
    if a > b {
        return Err(bad());
    }
    Ok((a, b))
}

impl SessionsConfig {
    fn from_vars(get: &impl Fn(&str) -> Option<String>) -> Result<SessionsConfig, String> {
        let d = SessionsConfig::default();
        let number = |k: &str, default: u64, min: u64, max: u64| -> Result<u64, String> {
            match get(k).filter(|s| !s.trim().is_empty()) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| (min..=max).contains(n))
                    .ok_or_else(|| {
                        format!("{k} must be a whole number from {min} to {max}, got {v:?}")
                    }),
            }
        };
        Ok(SessionsConfig {
            max_per_user: number(
                "OPNTERM_SESSIONS_MAX_PER_USER",
                d.max_per_user as u64,
                1,
                1000,
            )? as usize,
            max_total: number("OPNTERM_SESSIONS_MAX_TOTAL", d.max_total as u64, 1, 10_000)?
                as usize,
            idle_secs: number(
                "OPNTERM_SESSIONS_IDLE_HOURS",
                d.idle_secs / 3600,
                1,
                24 * 365,
            )? * 3600,
            idle_tmux_secs: number(
                "OPNTERM_SESSIONS_IDLE_TMUX_HOURS",
                d.idle_tmux_secs / 3600,
                1,
                24 * 365,
            )? * 3600,
            scrollback: number(
                "OPNTERM_SESSIONS_SCROLLBACK",
                d.scrollback as u64,
                0,
                100_000,
            )? as usize,
            tunnel_ports: tunnel_ports(get)?.0,
            published_ports: tunnel_ports(get)?.1,
            tunnels_loopback: match get("OPNTERM_TUNNELS_LOOPBACK_ONLY")
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref()
            {
                None | Some("") | Some("false") | Some("0") | Some("no") => false,
                Some("true") | Some("1") | Some("yes") => true,
                Some(v) => {
                    return Err(format!(
                        "OPNTERM_TUNNELS_LOOPBACK_ONLY must be true or false, got {v:?}"
                    ));
                }
            },
        })
    }
}

type TunnelPorts = ((u16, u16), Option<(u16, u16)>);

/// The two tunnel port ranges, which must not overlap: a tunnel nobody
/// published must never land on a published port.
fn tunnel_ports(get: &impl Fn(&str) -> Option<String>) -> Result<TunnelPorts, String> {
    let ports = match get("OPNTERM_TUNNELS_PORTS").filter(|s| !s.trim().is_empty()) {
        None => SessionsConfig::default().tunnel_ports,
        Some(s) => port_range("OPNTERM_TUNNELS_PORTS", &s)?,
    };
    let published = get("OPNTERM_TUNNELS_PUBLISHED_PORTS")
        .filter(|s| !s.trim().is_empty())
        .map(|s| port_range("OPNTERM_TUNNELS_PUBLISHED_PORTS", &s))
        .transpose()?;
    if let Some((a, b)) = published
        && a <= ports.1
        && ports.0 <= b
    {
        return Err(
            "OPNTERM_TUNNELS_PORTS and OPNTERM_TUNNELS_PUBLISHED_PORTS must not overlap".into(),
        );
    }
    Ok((ports, published))
}

/// Where the relay may connect to, and how much it may carry. The built-in
/// rules (no loopback, link-local or cloud metadata addresses, nor the
/// server's own) are in `relay::policy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayConfig {
    /// `OPNTERM_RELAY_ALLOW`: when not empty, only these networks, and the
    /// built-in rules no longer apply to them (to reach a host on this
    /// machine, for example).
    pub allow: Vec<Cidr>,
    /// `OPNTERM_RELAY_DENY`: never these networks (wins over `allow`).
    pub deny: Vec<Cidr>,
    /// `OPNTERM_RELAY_PORTS`: only these ports (inclusive ranges); empty is any.
    pub ports: Vec<(u16, u16)>,
    /// `OPNTERM_RELAY_TELNET`: whether Telnet (unencrypted) may be relayed.
    pub telnet: bool,
    /// `OPNTERM_RELAY_MAX_PER_USER`: open connections per account.
    pub max_per_user: usize,
    /// `OPNTERM_RELAY_MAX_TOTAL`: open connections on the whole server.
    pub max_total: usize,
    /// `OPNTERM_RELAY_IDLE_MINUTES`: a connection with no bytes either way
    /// for this long is closed.
    pub idle_secs: u64,
    /// `OPNTERM_RELAY_RATE_KBPS`: bytes per second per account (both ways
    /// together), in KiB; 0 is no limit.
    pub rate_kib: u64,
    /// Host networking (`OPNTERM_DISCOVERY_NETWORK=host`): the server's
    /// networks are the machine's, so only its own addresses are refused,
    /// not the networks they are on.
    pub host_network: bool,
}

impl Default for RelayConfig {
    fn default() -> Self {
        RelayConfig {
            allow: Vec::new(),
            deny: Vec::new(),
            ports: Vec::new(),
            telnet: true,
            max_per_user: 10,
            max_total: 200,
            idle_secs: 30 * 60,
            rate_kib: 0,
            host_network: false,
        }
    }
}

impl RelayConfig {
    fn from_vars(get: &impl Fn(&str) -> Option<String>) -> Result<RelayConfig, String> {
        let d = RelayConfig::default();
        let var = |k: &str| get(k).filter(|s| !s.trim().is_empty());
        let number = |k: &str, default: u64, min: u64| -> Result<u64, String> {
            match var(k) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n >= min)
                    .ok_or_else(|| {
                        format!("{k} must be a whole number of at least {min}, got {v:?}")
                    }),
            }
        };
        Ok(RelayConfig {
            allow: match var("OPNTERM_RELAY_ALLOW") {
                None => Vec::new(),
                Some(s) => parse_cidr_list("OPNTERM_RELAY_ALLOW", &s)?,
            },
            deny: match var("OPNTERM_RELAY_DENY") {
                None => Vec::new(),
                Some(s) => parse_cidr_list("OPNTERM_RELAY_DENY", &s)?,
            },
            ports: match var("OPNTERM_RELAY_PORTS") {
                None => Vec::new(),
                Some(s) => parse_ports(&s)?,
            },
            telnet: match var("OPNTERM_RELAY_TELNET").map(|v| v.trim().to_ascii_lowercase()) {
                None => d.telnet,
                Some(v) if ["1", "true", "yes", "on"].contains(&v.as_str()) => true,
                Some(v) if ["0", "false", "no", "off"].contains(&v.as_str()) => false,
                Some(v) => {
                    return Err(format!(
                        "OPNTERM_RELAY_TELNET must be true or false, got {v:?}"
                    ));
                }
            },
            max_per_user: number("OPNTERM_RELAY_MAX_PER_USER", d.max_per_user as u64, 1)? as usize,
            max_total: number("OPNTERM_RELAY_MAX_TOTAL", d.max_total as u64, 1)? as usize,
            idle_secs: number("OPNTERM_RELAY_IDLE_MINUTES", d.idle_secs / 60, 1)?
                .saturating_mul(60),
            rate_kib: number("OPNTERM_RELAY_RATE_KBPS", d.rate_kib, 0)?,
            host_network: false,
        })
    }

    /// Whether `port` may be connected to.
    pub fn port_allowed(&self, port: u16) -> bool {
        port != 0
            && (self.ports.is_empty() || self.ports.iter().any(|(a, b)| (*a..=*b).contains(&port)))
    }
}

/// `22, 23, 2200-2299`.
fn parse_ports(s: &str) -> Result<Vec<(u16, u16)>, String> {
    s.split([',', ' '])
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let bad =
                || format!("OPNTERM_RELAY_PORTS: {p:?} is not a port or a range like 2200-2299");
            let num = |n: &str| {
                n.trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(bad)
            };
            match p.split_once('-') {
                Some((a, b)) => {
                    let (a, b) = (num(a)?, num(b)?);
                    if a > b {
                        return Err(bad());
                    }
                    Ok((a, b))
                }
                None => num(p).map(|n| (n, n)),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"; // 32 zero bytes

    /// 32 bytes of 9.
    const SESSIONS: &str = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk";

    fn cfg(vars: &[(&str, &str)]) -> Result<Config, String> {
        let mut m: HashMap<String, String> = [
            ("OPNTERM_PUBLIC_URL", "https://opnterm.example.net/"),
            ("OPNTERM_SECRET_KEY", SECRET),
            ("OPNTERM_SESSIONS_KEY", SESSIONS),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in vars {
            if v.is_empty() {
                m.remove(*k);
            } else {
                m.insert(k.to_string(), v.to_string());
            }
        }
        Config::from_vars(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.public_url, "https://opnterm.example.net");
        assert_eq!(c.port, 8740);
        assert_eq!(c.data_dir, PathBuf::from("/data"));
        assert_eq!(c.db_path(), PathBuf::from("/data/opnterm-server.db"));
        assert_eq!(c.secret_key.len(), 32);
        assert_eq!(c.trusted_proxies, default_trusted_proxies());
        assert!(!format!("{c:?}").contains(SECRET));
        assert_eq!(c.sync_quota, SyncQuota::default());
        assert_eq!(c.backup_dir, PathBuf::from("/backups"));
        assert_eq!(c.test_sftp_key, None);
        assert_eq!(c.web_dir, PathBuf::from(DEFAULT_WEB_DIR));
        let c = cfg(&[("OPNTERM_WEB_DIR", "/srv/web")]).unwrap();
        assert_eq!(c.web_dir, PathBuf::from("/srv/web"));
        assert_eq!(c.sync_quota.max_items, 50_000);
        assert_eq!(c.sync_quota.max_bytes, 200 * 1024 * 1024);
        assert_eq!(c.relay, RelayConfig::default());
        assert_eq!(c.sessions, SessionsConfig::default());
        assert_eq!(c.discovery, DiscoveryConfig::default());
        assert_eq!(c.bind, IpAddr::from([0, 0, 0, 0]));
    }

    #[test]
    fn discovery_settings() {
        use opnterm_proto::discovery::NetworkMode;
        let c = cfg(&[
            ("OPNTERM_DISCOVERY", "false"),
            ("OPNTERM_DISCOVERY_NETWORK", "host"),
            ("OPNTERM_DISCOVERY_MAX_ADDRESSES", "256"),
            ("OPNTERM_DISCOVERY_CAPTURE", "yes"),
            ("OPNTERM_BIND", "127.0.0.1"),
        ])
        .unwrap();
        assert!(!c.discovery.enabled);
        assert_eq!(c.discovery.network, NetworkMode::Host);
        assert_eq!(c.discovery.max_addresses, 256);
        assert!(c.discovery.capture);
        assert!(c.relay.host_network);
        assert_eq!(c.bind, IpAddr::from([127, 0, 0, 1]));
        for (k, v) in [
            ("OPNTERM_DISCOVERY", "maybe"),
            ("OPNTERM_DISCOVERY_NETWORK", "macvlan"),
            ("OPNTERM_DISCOVERY_MAX_ADDRESSES", "0"),
            ("OPNTERM_DISCOVERY_MAX_ADDRESSES", "2048"),
            ("OPNTERM_DISCOVERY_CAPTURE", "2"),
            ("OPNTERM_BIND", "localhost"),
        ] {
            let e = cfg(&[(k, v)]).unwrap_err();
            assert!(e.contains(k), "{e}");
        }
    }

    #[test]
    fn sessions_key_is_required() {
        let e = cfg(&[("OPNTERM_SESSIONS_KEY", "")]).err().unwrap();
        assert!(e.contains("OPNTERM_SESSIONS_KEY is required"), "{e}");
        assert!(e.contains("openssl rand -base64 32"), "{e}");
    }

    #[test]
    fn sessions_key() {
        let key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"; // 32 bytes of 1
        let c = cfg(&[("OPNTERM_SESSIONS_KEY", key)]).unwrap();
        assert_eq!(*c.sessions_key, [1u8; 32]);
        let c = cfg(&[("OPNTERM_SESSIONS_KEY", key)]).unwrap();
        assert!(!format!("{c:?}").contains(key));
        // From a file (a Docker secret), first line only.
        let dir = std::env::temp_dir().join(format!("opnterm-sk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("key");
        std::fs::write(&f, format!("{key}\n")).unwrap();
        let c = cfg(&[
            ("OPNTERM_SESSIONS_KEY", ""),
            ("OPNTERM_SESSIONS_KEY_FILE", f.to_str().unwrap()),
        ])
        .unwrap();
        assert_eq!(*c.sessions_key, [1u8; 32]);
        assert!(
            cfg(&[
                ("OPNTERM_SESSIONS_KEY", key),
                ("OPNTERM_SESSIONS_KEY_FILE", f.to_str().unwrap())
            ])
            .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
        // Not 32 bytes, not base64, or the same as the secret key: refused.
        assert!(cfg(&[("OPNTERM_SESSIONS_KEY", "AQEB")]).is_err());
        assert!(cfg(&[("OPNTERM_SESSIONS_KEY", "not base64!")]).is_err());
        let e = cfg(&[("OPNTERM_SESSIONS_KEY", SECRET)]).err().unwrap();
        assert!(e.contains("must not be the same"), "{e}");
    }

    #[test]
    fn sessions_settings() {
        let c = cfg(&[
            ("OPNTERM_SESSIONS_MAX_PER_USER", "2"),
            ("OPNTERM_SESSIONS_MAX_TOTAL", "9"),
            ("OPNTERM_SESSIONS_IDLE_HOURS", "3"),
            ("OPNTERM_SESSIONS_IDLE_TMUX_HOURS", "30"),
            ("OPNTERM_SESSIONS_SCROLLBACK", "0"),
        ])
        .unwrap()
        .sessions;
        assert_eq!(
            (
                c.max_per_user,
                c.max_total,
                c.idle_secs,
                c.idle_tmux_secs,
                c.scrollback
            ),
            (2, 9, 3 * 3600, 30 * 3600, 0)
        );
        // #116: room for closed tabs, and plain terminals end sooner.
        let d = cfg(&[]).unwrap().sessions;
        assert_eq!(
            (d.max_per_user, d.max_total, d.idle_secs, d.idle_tmux_secs),
            (20, 200, 8 * 3600, 24 * 3600)
        );
        for (k, v) in [
            ("OPNTERM_SESSIONS_MAX_PER_USER", "0"),
            ("OPNTERM_SESSIONS_IDLE_HOURS", "0"),
            ("OPNTERM_SESSIONS_SCROLLBACK", "1000000"),
            ("OPNTERM_SESSIONS_MAX_TOTAL", "many"),
        ] {
            assert!(cfg(&[(k, v)]).is_err(), "{k}={v}");
        }
    }

    #[test]
    fn tunnel_and_previous_key_settings() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.sessions.tunnel_ports, (20000, 20999));
        assert_eq!(c.sessions.published_ports, None);
        assert!(!c.sessions.tunnels_loopback);
        let c = cfg(&[
            ("OPNTERM_TUNNELS_PORTS", "30000-30099"),
            ("OPNTERM_TUNNELS_PUBLISHED_PORTS", "9000-9019"),
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
        ])
        .unwrap()
        .sessions;
        assert_eq!(
            (c.tunnel_ports, c.published_ports, c.tunnels_loopback),
            ((30000, 30099), Some((9000, 9019)), true)
        );
        for (k, v) in [
            ("OPNTERM_TUNNELS_PUBLISHED_PORTS", "20500-20600"),
            ("OPNTERM_TUNNELS_PORTS", "80"),
            ("OPNTERM_TUNNELS_PORTS", "9-1"),
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "maybe"),
        ] {
            assert!(cfg(&[(k, v)]).is_err(), "{k}={v}");
        }
        // The previous key needs a current one.
        let key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
        assert!(
            cfg(&[
                ("OPNTERM_SESSIONS_KEY", ""),
                ("OPNTERM_SESSIONS_KEY_PREVIOUS", key)
            ])
            .is_err()
        );
        let c = cfg(&[
            (
                "OPNTERM_SESSIONS_KEY",
                "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI",
            ),
            ("OPNTERM_SESSIONS_KEY_PREVIOUS", key),
        ])
        .unwrap();
        assert_eq!(*c.sessions_key_previous.unwrap(), [1u8; 32]);
        assert!(!format!("{:?}", cfg(&[]).unwrap()).contains("AQEB"));
    }

    #[test]
    fn relay_settings() {
        let c = cfg(&[
            ("OPNTERM_RELAY_ALLOW", "192.168.1.0/24 10.0.0.0/8"),
            ("OPNTERM_RELAY_DENY", "192.168.1.1"),
            ("OPNTERM_RELAY_PORTS", "22, 23,2200-2299"),
            ("OPNTERM_RELAY_TELNET", "off"),
            ("OPNTERM_RELAY_MAX_PER_USER", "3"),
            ("OPNTERM_RELAY_MAX_TOTAL", "50"),
            ("OPNTERM_RELAY_IDLE_MINUTES", "5"),
            ("OPNTERM_RELAY_RATE_KBPS", "512"),
        ])
        .unwrap()
        .relay;
        assert_eq!(c.allow.len(), 2);
        assert_eq!(c.deny, vec![Cidr::parse("192.168.1.1/32").unwrap()]);
        assert_eq!(c.ports, vec![(22, 22), (23, 23), (2200, 2299)]);
        assert!(!c.telnet);
        assert_eq!(
            (c.max_per_user, c.max_total, c.idle_secs, c.rate_kib),
            (3, 50, 300, 512)
        );
        assert!(c.port_allowed(2250) && c.port_allowed(22));
        assert!(!c.port_allowed(80) && !c.port_allowed(0));
        assert!(RelayConfig::default().port_allowed(443));
        assert!(!RelayConfig::default().port_allowed(0));
        for (k, v) in [
            ("OPNTERM_RELAY_PORTS", "0"),
            ("OPNTERM_RELAY_PORTS", "30-20"),
            ("OPNTERM_RELAY_PORTS", "ssh"),
            ("OPNTERM_RELAY_ALLOW", "lan"),
            ("OPNTERM_RELAY_TELNET", "maybe"),
            ("OPNTERM_RELAY_MAX_PER_USER", "0"),
            ("OPNTERM_RELAY_IDLE_MINUTES", "-1"),
        ] {
            assert!(cfg(&[(k, v)]).is_err(), "{k}={v}");
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    fn test_sync_quota_in_debug_builds() {
        let c = cfg(&[("OPNTERM_TEST_SYNC_QUOTA", "3, 1000")]).unwrap();
        assert_eq!(
            c.sync_quota,
            SyncQuota {
                max_items: 3,
                max_bytes: 1000
            }
        );
        assert!(cfg(&[("OPNTERM_TEST_SYNC_QUOTA", "3")]).is_err());
        assert!(cfg(&[("OPNTERM_TEST_SYNC_QUOTA", "a,b")]).is_err());
    }

    #[test]
    fn public_url_validation() {
        for bad in [
            "",
            "opnterm.example.net",
            "ftp://x.y",
            "https://",
            "https:///path",
            "https://a b",
            "https://u@host",
            "https://x/<script>",
        ] {
            assert!(cfg(&[("OPNTERM_PUBLIC_URL", bad)]).is_err(), "{bad}");
        }
        let c = cfg(&[("OPNTERM_PUBLIC_URL", "http://192.168.1.5:8740//")]).unwrap();
        assert_eq!(c.public_url, "http://192.168.1.5:8740");
    }

    #[test]
    fn secret_validation() {
        assert!(cfg(&[("OPNTERM_SECRET_KEY", "")]).is_err());
        assert!(cfg(&[("OPNTERM_SECRET_KEY", "dG9vIHNob3J0")]).is_err());
        assert!(cfg(&[("OPNTERM_SECRET_KEY", "!!!not base64!!!")]).is_err());
        // Standard base64 with padding and + / characters.
        let std64 = STANDARD.encode([0xfbu8; 33]);
        assert!(std64.contains('+') || std64.contains('/'));
        assert_eq!(
            cfg(&[("OPNTERM_SECRET_KEY", &std64)])
                .unwrap()
                .secret_key
                .len(),
            33
        );
    }

    #[test]
    fn port_parsing() {
        assert_eq!(cfg(&[("OPNTERM_PORT", "0")]).unwrap().port, 0);
        assert_eq!(cfg(&[("OPNTERM_PORT", "9000")]).unwrap().port, 9000);
        assert!(cfg(&[("OPNTERM_PORT", "70000")]).is_err());
        assert!(cfg(&[("OPNTERM_PORT", "x")]).is_err());
    }

    #[test]
    fn cidrs() {
        let c = cfg(&[(
            "OPNTERM_TRUSTED_PROXIES",
            "173.245.48.0/20, 2400:cb00::/32 10.1.2.3",
        )])
        .unwrap();
        assert_eq!(c.trusted_proxies.len(), 3);
        let n = c.trusted_proxies[0];
        assert!(n.contains("173.245.63.255".parse().unwrap()));
        assert!(!n.contains("173.245.64.0".parse().unwrap()));
        assert!(n.contains("::ffff:173.245.48.1".parse().unwrap()));
        assert!(c.trusted_proxies[1].contains("2400:cb00::1".parse().unwrap()));
        assert!(c.trusted_proxies[2].contains("10.1.2.3".parse().unwrap()));
        assert!(!c.trusted_proxies[2].contains("10.1.2.4".parse().unwrap()));
        assert!(cfg(&[("OPNTERM_TRUSTED_PROXIES", "10.0.0.0/33")]).is_err());
        assert!(cfg(&[("OPNTERM_TRUSTED_PROXIES", "nope")]).is_err());
        let all = Cidr::parse("0.0.0.0/0").unwrap();
        assert!(all.contains("8.8.8.8".parse().unwrap()));
        let d = default_trusted_proxies();
        assert!(d.iter().any(|c| c.contains("::1".parse().unwrap())));
        assert!(d.iter().any(|c| c.contains("fd00::5".parse().unwrap())));
        assert!(!d.iter().any(|c| c.contains("8.8.8.8".parse().unwrap())));
    }
}
