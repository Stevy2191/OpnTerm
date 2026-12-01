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
    /// Debug builds only (`OPNTERM_TEST_SFTP_KEY`): an OpenSSH private key
    /// file the server uses for SFTP backups instead of its own key.
    pub test_sftp_key: Option<PathBuf>,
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
        let trusted_proxies = match get("OPNTERM_TRUSTED_PROXIES") {
            None => default_trusted_proxies(),
            Some(s) => parse_cidr_list(&s)?,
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
            test_sftp_key: test_sftp_key(&get),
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

#[cfg(not(debug_assertions))]
fn sync_quota(_get: &impl Fn(&str) -> Option<String>) -> Result<SyncQuota, String> {
    Ok(SyncQuota::default())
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

fn parse_cidr_list(s: &str) -> Result<Vec<Cidr>, String> {
    s.split([',', ' '])
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            Cidr::parse(p)
                .ok_or_else(|| format!("OPNTERM_TRUSTED_PROXIES: {p:?} is not an IP or CIDR"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"; // 32 zero bytes

    fn cfg(vars: &[(&str, &str)]) -> Result<Config, String> {
        let mut m: HashMap<String, String> = [
            ("OPNTERM_PUBLIC_URL", "https://opnterm.example.net/"),
            ("OPNTERM_SECRET_KEY", SECRET),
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
        assert_eq!(c.sync_quota.max_items, 50_000);
        assert_eq!(c.sync_quota.max_bytes, 200 * 1024 * 1024);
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
