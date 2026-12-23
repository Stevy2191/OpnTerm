// SPDX-License-Identifier: AGPL-3.0-or-later
//! Network discovery on the server: the app's scanner (`opnterm-scan`),
//! type guess and inventory (`opnterm-discovery`) run here, on the
//! server's own network, for the web page.
//!
//! - Who may scan ([`access`]): admins, and members an admin allowed;
//!   nobody when `OPNTERM_DISCOVERY=false` or an admin turned Network
//!   discovery off. A disabled account is refused before it gets here.
//! - What may be scanned: what the relay may reach (its rules, the same
//!   `OPNTERM_RELAY_ALLOW` and `_DENY`), at most
//!   `OPNTERM_DISCOVERY_MAX_ADDRESSES` addresses a scan; one scan at a time
//!   per account and [`MAX_RUNNING`] on the server ([`scan`]).
//! - What is kept ([`store`]): each network belongs to the account whose
//!   scan found it; members see their own, admins everyone's, and with
//!   Shared inventory on everyone allowed sees and adds to all of them.
//! - Scheduled scans ([`schedules`]), when an admin turned them on.
//! - The topology ([`switches`]): managed switches polled over SNMP, their
//!   secrets sealed at rest; only admins manage them.
//! - Passive listening ([`passive`]) with host networking: Bonjour
//!   announcements, and (`OPNTERM_DISCOVERY_CAPTURE`) ARP and DHCP through
//!   the `opnterm-capture` helper, mark remembered devices as heard.
//! - The admin's log: who scanned which range, when, and how many devices
//!   were found (never names or banners).

pub mod passive;
pub mod scan;
pub mod schedules;
pub mod store;
pub mod switches;

use crate::api::{AdminUser, AuthUser, State};
use crate::config::DiscoveryConfig;
use crate::error::AppError;
use crate::now;
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::ErrorCode;
use opnterm_proto::discovery::{Interface, LogEntry, LogResponse, NetworkMode, Status};
use rusqlite::{OptionalExtension, params};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};

/// Scans running on the whole server at once.
pub const MAX_RUNNING: usize = 3;
const LOG_KEEP_SECS: i64 = 365 * 24 * 60 * 60;
const LOG_KEEP_ROWS: i64 = 10_000;
const LOG_PAGE: i64 = 200;

/// Discovery's state while the server runs.
pub struct Discovery {
    pub config: DiscoveryConfig,
    pub scans: scan::Scans,
    /// The passive listeners are running.
    pub listening: AtomicBool,
    pub capture: AtomicBool,
    pub passive: passive::Heard,
    /// One poll of a switch at a time, by switch.
    pub polling:
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
}

impl Discovery {
    pub fn new(config: DiscoveryConfig) -> Discovery {
        Discovery {
            config,
            scans: scan::Scans::default(),
            listening: AtomicBool::new(false),
            capture: AtomicBool::new(false),
            passive: passive::Heard::default(),
            polling: Default::default(),
        }
    }
}

/// Who is asking: they see and change only what is theirs.
#[derive(Debug, Clone)]
pub struct Access {
    pub uid: String,
    pub email: String,
}

impl Access {
    /// Sees (and changes) what `owner` owns.
    pub fn sees(&self, owner: &str) -> bool {
        owner == self.uid
    }
}

/// Why nobody may scan from this server, or `None`: only its own
/// configuration can turn discovery off.
fn why_not(config: &DiscoveryConfig) -> Option<&'static str> {
    (!config.enabled)
        .then_some("network discovery is turned off in this server's settings (OPNTERM_DISCOVERY)")
}

/// `user` as discovery sees them, or `forbidden` with why.
pub(crate) fn access(state: &State, user: &AuthUser) -> Result<Access, AppError> {
    if let Some(why) = why_not(&state.discovery.config) {
        return Err(AppError::Api(ErrorCode::Forbidden, why));
    }
    Ok(Access {
        uid: user.uid.clone(),
        email: user.email.clone(),
    })
}

/// The account `uid` (a schedule's owner), unless it is disabled.
pub(crate) async fn permitted(state: &State, uid: &str) -> Result<Option<Access>, AppError> {
    let id = uid.to_string();
    let email: Option<String> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT email FROM users WHERE id = ?1 AND disabled = 0",
                [&id],
                |r| r.get(0),
            )
            .optional()?)
        })
        .await?;
    Ok(email
        .filter(|_| state.discovery.config.enabled)
        .map(|email| Access {
            uid: uid.to_string(),
            email,
        }))
}

/// An address of `net` other than `own`, to ask the relay about.
fn probe_address(base: Ipv4Addr, prefix: u8, own: Ipv4Addr) -> Ipv4Addr {
    let first = if prefix >= 31 {
        u32::from(base)
    } else {
        u32::from(base) + 1
    };
    if first == u32::from(own) && prefix < 30 {
        Ipv4Addr::from(first + 1)
    } else {
        Ipv4Addr::from(first)
    }
}

/// The server's networks, and whether the relay's rules allow scanning
/// them.
pub(crate) fn interfaces(state: &State) -> Vec<Interface> {
    opnterm_scan::interfaces()
        .into_iter()
        .map(|i| {
            let probe = probe_address(i.network.base(), i.network.prefix(), i.addr);
            Interface {
                allowed: state.relay.refuses(IpAddr::V4(probe)).is_none(),
                subnet: i.network.to_string(),
                name: i.name,
            }
        })
        .collect()
}

/// `GET /v1/discovery`.
pub async fn status(S(state): S<State>, user: AuthUser) -> Result<Json<Status>, AppError> {
    let why = why_not(&state.discovery.config);
    let access = Access {
        uid: user.uid.clone(),
        email: user.email.clone(),
    };
    let d = &state.discovery;
    Ok(Json(Status {
        allowed: why.is_none(),
        why_not: why.map(str::to_string),
        network: d.config.network,
        capture: d.capture.load(Ordering::Relaxed),
        listening: d.listening.load(Ordering::Relaxed),
        max_addresses: d.config.max_addresses,
        interfaces: if why.is_none() {
            interfaces(&state)
        } else {
            Vec::new()
        },
        shared_inventory: false,
        scheduled_scans: true,
        running: if why.is_none() {
            d.scans.running_for(&access)
        } else {
            Vec::new()
        },
    }))
}

/// The account was disabled: its scans stop.
pub(crate) fn forget_user(state: &State, uid: &str) {
    state
        .discovery
        .scans
        .stop_where(|s| s.owner == uid, "the account was disabled");
}

/// A scan started: its line in the log.
pub(crate) fn log_start(
    c: &rusqlite::Connection,
    scan: &str,
    a: &Access,
    targets: &str,
    started_ms: i64,
    scheduled: bool,
) -> Result<(), AppError> {
    let now = now();
    c.execute(
        "DELETE FROM discovery_log WHERE started < ?1",
        [(now - LOG_KEEP_SECS) * 1000],
    )?;
    c.execute(
        "DELETE FROM discovery_log WHERE id <= (SELECT id FROM discovery_log
         ORDER BY id DESC LIMIT 1 OFFSET ?1)",
        [LOG_KEEP_ROWS],
    )?;
    c.execute(
        "INSERT INTO discovery_log (scan, user_id, email, targets, started, outcome, scheduled)
         VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6)",
        params![scan, a.uid, a.email, targets, started_ms, scheduled],
    )?;
    Ok(())
}

/// A scan ended: how it went.
pub(crate) fn log_end(
    c: &rusqlite::Connection,
    scan: &str,
    ended_ms: i64,
    found: u32,
    outcome: &str,
) -> Result<(), AppError> {
    c.execute(
        "UPDATE discovery_log SET ended = ?2, found = ?3, outcome = ?4 WHERE scan = ?1",
        params![scan, ended_ms, found, outcome],
    )?;
    Ok(())
}

/// A scan's devices were asked over SNMP: its line in the log. The
/// community is not here, nor anywhere stored.
pub(crate) fn log_ask(
    c: &rusqlite::Connection,
    scan: &str,
    a: &Access,
    targets: &str,
    at_ms: i64,
    found: u32,
) -> Result<(), AppError> {
    c.execute(
        "INSERT INTO discovery_log
         (scan, user_id, email, targets, started, ended, found, outcome, scheduled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, 'asked over SNMP', 0)",
        params![scan, a.uid, a.email, targets, at_ms, found],
    )?;
    Ok(())
}

/// `GET /v1/admin/discovery/log`: the asker's own newest scans, newest
/// first.
pub async fn read_log(S(state): S<State>, admin: AdminUser) -> Result<Json<LogResponse>, AppError> {
    let entries = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT email, targets, started, ended, found, outcome, scheduled
                 FROM discovery_log WHERE user_id = ?2 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = st.query_map(params![LOG_PAGE, admin.0.uid], |r| {
                Ok(LogEntry {
                    email: r.get(0)?,
                    targets: r.get(1)?,
                    started_ms: r.get(2)?,
                    ended_ms: r.get(3)?,
                    found: r.get(4)?,
                    outcome: r.get(5)?,
                    scheduled: r.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(LogResponse { entries }))
}

/// With host networking, starts the passive listeners; then the
/// scheduler and the switches' polls.
pub fn spawn(state: State) {
    if state.discovery.config.enabled && state.discovery.config.network == NetworkMode::Host {
        passive::spawn(state.clone());
    }
    schedules::spawn(state.clone());
    switches::spawn(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_servers_configuration_turns_discovery_off() {
        let on = DiscoveryConfig::default();
        let off = DiscoveryConfig {
            enabled: false,
            ..Default::default()
        };
        assert_eq!(why_not(&on), None);
        assert!(why_not(&off).unwrap().contains("OPNTERM_DISCOVERY"));
    }

    #[test]
    fn the_address_asked_about_is_not_the_servers() {
        let b = Ipv4Addr::new(192, 168, 1, 0);
        assert_eq!(
            probe_address(b, 24, Ipv4Addr::new(192, 168, 1, 5)),
            Ipv4Addr::new(192, 168, 1, 1)
        );
        assert_eq!(
            probe_address(b, 24, Ipv4Addr::new(192, 168, 1, 1)),
            Ipv4Addr::new(192, 168, 1, 2)
        );
        assert_eq!(
            probe_address(Ipv4Addr::new(10, 0, 0, 7), 32, Ipv4Addr::new(10, 0, 0, 7)),
            Ipv4Addr::new(10, 0, 0, 7)
        );
    }
}
