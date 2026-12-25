// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rate limiting and account lockout, and the client address behind trusted
//! proxies.
//!
//! Attempts are rows in `login_attempts` (`key`, `at`). Keys:
//! - `ip:<addr>`: failed sign-in, TOTP, password and invite/setup-token
//!   attempts from one address (IPv6: its /64). 20 in 10 minutes blocks the
//!   address for the rest of the window.
//! - `pre:<addr>`: every prelogin request; 60 a minute.
//! - `acct:<email>`: failures for one account (known or not, so a lockout
//!   reveals nothing). 5 lock it for 1, then 5, 15 and 60 minutes; the block
//!   count lives in `lockouts`. A full sign-in clears it.
//! - `invite:<user id>`: every invitation to a shared workspace; 30 an hour.
//!
//! Checks run before any Argon2 work. Endpoints that run Argon2 *reserve* an
//! attempt in the same database call as the check (the connection is shared
//! and serialized, so concurrent requests can't all slip past the limit) and
//! release it once the attempt turns out to be good, or once the request
//! ends without a verdict (Argon2 queue full, internal error). A client that
//! disconnects mid-request keeps its reservation: its handler future is
//! dropped, and an abandoned attempt counts as a failure.

use crate::config::Cidr;
use crate::error::AppError;
use axum::http::HeaderMap;
use rusqlite::{Connection, OptionalExtension, params};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicI64, Ordering};

/// A sliding-window limit: at most `max` events in `window` seconds.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub max: usize,
    pub window: i64,
}

pub const IP_FAILURES: Limit = Limit {
    max: 20,
    window: 10 * 60,
};
pub const PRELOGIN_REQUESTS: Limit = Limit {
    max: 60,
    window: 60,
};
/// Invitations to shared workspaces one account sends.
pub const INVITES: Limit = Limit {
    max: 30,
    window: 60 * 60,
};
/// Account failures before a lockout.
pub const ACCOUNT_FAILURES: usize = 5;
/// Lockout length for the 1st, 2nd, 3rd and every further block.
const BACKOFF: [i64; 4] = [60, 5 * 60, 15 * 60, 60 * 60];
/// Attempts and finished lockouts older than this are forgotten.
pub const RETENTION: i64 = 24 * 60 * 60;
const PRUNE_EVERY: i64 = 10 * 60;

impl Limit {
    /// `None` if one more event is allowed at `now`; otherwise the seconds
    /// until it is (when enough of `events` have left the window).
    pub fn limit_state(&self, events: &[i64], now: i64) -> Option<u64> {
        let mut recent: Vec<i64> = events
            .iter()
            .copied()
            .filter(|&t| t > now - self.window)
            .collect();
        if recent.len() < self.max {
            return None;
        }
        recent.sort_unstable();
        let frees_up = recent[recent.len() - self.max] + self.window;
        Some((frees_up - now).max(1) as u64)
    }
}

/// Lockout length of block number `blocks` (1-based), capped at an hour.
pub fn backoff(blocks: u32) -> i64 {
    let i = (blocks.max(1) - 1) as usize;
    BACKOFF[i.min(BACKOFF.len() - 1)]
}

#[derive(Debug, PartialEq, Eq)]
pub enum AccountState {
    Open,
    /// Locked; retry after this many seconds.
    Blocked(u64),
    /// Too many failures: start block number `blocks`, ending at `until`.
    NewBlock {
        blocks: u32,
        until: i64,
    },
}

/// `failures`: failed attempts since the last block; `lock`: (blocks, until)
/// of the last block, if any. The block count resets a day after the last
/// block ended.
pub fn account_state(failures: usize, lock: Option<(u32, i64)>, now: i64) -> AccountState {
    if let Some((_, until)) = lock
        && until > now
    {
        return AccountState::Blocked((until - now) as u64);
    }
    if failures < ACCOUNT_FAILURES {
        return AccountState::Open;
    }
    let previous = match lock {
        Some((blocks, until)) if now - until < RETENTION => blocks,
        _ => 0,
    };
    let blocks = previous + 1;
    AccountState::NewBlock {
        blocks,
        until: now + backoff(blocks),
    }
}

/// What an attempt is counted against.
#[derive(Debug, Clone)]
pub enum Key {
    Ip(IpAddr),
    Prelogin(IpAddr),
    /// A normalized email.
    Account(String),
    /// Invitations to shared workspaces, by the account that sends them.
    Invite(String),
}

impl Key {
    fn name(&self) -> String {
        match self {
            Key::Ip(ip) => format!("ip:{}", addr_key(*ip)),
            Key::Prelogin(ip) => format!("pre:{}", addr_key(*ip)),
            Key::Account(email) => account_key(email),
            Key::Invite(uid) => format!("invite:{uid}"),
        }
    }
}

fn account_key(email: &str) -> String {
    format!("acct:{email}")
}

/// IPv4 as is; IPv6 by its /64, which one client usually controls whole.
fn addr_key(ip: IpAddr) -> String {
    match canonical(ip) {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let net = Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64));
            format!("{net}/64")
        }
    }
}

fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

/// The client's address. The TCP peer, unless the peer is a trusted proxy:
/// then `CF-Connecting-IP`, else the right-most `X-Forwarded-For` entry that
/// is not itself a trusted proxy. Headers from untrusted peers are ignored.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[Cidr]) -> IpAddr {
    let peer = canonical(peer);
    let is_trusted = |ip: IpAddr| trusted.iter().any(|c| c.contains(ip));
    if !is_trusted(peer) {
        return peer;
    }
    if let Some(ip) = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_hop)
    {
        return canonical(ip);
    }
    let hops: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .collect();
    let mut nearest = peer;
    for hop in hops.iter().rev() {
        // An entry we can't read: stop at the last address we could trust.
        let Some(ip) = parse_hop(hop).map(canonical) else {
            break;
        };
        if !is_trusted(ip) {
            return ip;
        }
        nearest = ip;
    }
    nearest
}

fn parse_hop(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    s.parse::<IpAddr>()
        .ok()
        .or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// True for errors that say nothing about whether an attempt was good: the
/// Argon2 queue was full, or something failed inside the server. Reserved
/// attempts are given back then (see `api::settle`), so a busy or broken
/// server doesn't lock out legitimate users.
pub fn is_no_verdict(e: &AppError) -> bool {
    matches!(e, AppError::RateLimited(_) | AppError::Internal(_))
}

/// Refuse with `rate_limited` if any key is blocked (recording nothing);
/// otherwise record one attempt per key and return their row ids.
pub fn reserve(c: &Connection, keys: &[Key], now: i64) -> Result<Vec<i64>, AppError> {
    check(c, keys, now)?;
    record(c, keys, now)
}

/// Refuse with `rate_limited` if any key is blocked.
pub fn check(c: &Connection, keys: &[Key], now: i64) -> Result<(), AppError> {
    maybe_prune(c, now)?;
    let mut wait = 0u64;
    for key in keys {
        let name = key.name();
        let w = match key {
            Key::Ip(_) => window_state(c, &name, IP_FAILURES, now)?,
            Key::Prelogin(_) => window_state(c, &name, PRELOGIN_REQUESTS, now)?,
            Key::Account(_) => account_check(c, &name, now)?,
            Key::Invite(_) => window_state(c, &name, INVITES, now)?,
        };
        wait = wait.max(w.unwrap_or(0));
    }
    if wait > 0 {
        return Err(AppError::TooManyAttempts(wait));
    }
    Ok(())
}

/// Record one attempt per key; returns their row ids.
pub fn record(c: &Connection, keys: &[Key], now: i64) -> Result<Vec<i64>, AppError> {
    let mut ids = Vec::with_capacity(keys.len());
    for key in keys {
        c.execute(
            "INSERT INTO login_attempts (key, at) VALUES (?1, ?2)",
            params![key.name(), now],
        )?;
        ids.push(c.last_insert_rowid());
    }
    Ok(ids)
}

/// The reserved attempts turned out good: forget them.
pub fn release(c: &Connection, ids: &[i64]) -> Result<(), AppError> {
    for id in ids {
        c.execute("DELETE FROM login_attempts WHERE rowid = ?1", [id])?;
    }
    Ok(())
}

/// A sign-in failed (wrong password or two-factor code): note it for the
/// status card. `user_id`: the account's, when there is one.
pub fn note_sign_in_failure(
    c: &Connection,
    user_id: Option<&str>,
    now: i64,
) -> Result<(), AppError> {
    c.execute(
        "DELETE FROM sign_in_failures WHERE at <= ?1",
        [now - RETENTION],
    )?;
    c.execute(
        "INSERT INTO sign_in_failures (at, user_id) VALUES (?1, ?2)",
        params![now, user_id],
    )?;
    Ok(())
}

/// Failed sign-ins in the last 24 hours: one account's, or every one's.
pub fn sign_in_failures(c: &Connection, user_id: Option<&str>, now: i64) -> Result<u32, AppError> {
    let n: i64 = match user_id {
        Some(u) => c.query_row(
            "SELECT COUNT(*) FROM sign_in_failures WHERE at > ?1 AND user_id = ?2",
            params![now - RETENTION, u],
            |r| r.get(0),
        )?,
        None => c.query_row(
            "SELECT COUNT(*) FROM sign_in_failures WHERE at > ?1",
            [now - RETENTION],
            |r| r.get(0),
        )?,
    };
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// A full sign-in (or equivalent proof): reset the account's counter and
/// lockout history.
pub fn clear_account(c: &Connection, email: &str) -> Result<(), AppError> {
    let key = account_key(email);
    c.execute("DELETE FROM login_attempts WHERE key = ?1", [&key])?;
    c.execute("DELETE FROM lockouts WHERE key = ?1", [&key])?;
    Ok(())
}

fn window_state(
    c: &Connection,
    key: &str,
    limit: Limit,
    now: i64,
) -> Result<Option<u64>, AppError> {
    let events: Vec<i64> = c
        .prepare_cached("SELECT at FROM login_attempts WHERE key = ?1 AND at > ?2")?
        .query_map(params![key, now - limit.window], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(limit.limit_state(&events, now))
}

fn account_check(c: &Connection, key: &str, now: i64) -> Result<Option<u64>, AppError> {
    let failures: i64 = c.query_row(
        "SELECT COUNT(*) FROM login_attempts WHERE key = ?1 AND at > ?2",
        params![key, now - RETENTION],
        |r| r.get(0),
    )?;
    let lock: Option<(u32, i64)> = c
        .query_row(
            "SELECT blocks, until FROM lockouts WHERE key = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match account_state(failures as usize, lock, now) {
        AccountState::Open => Ok(None),
        AccountState::Blocked(secs) => Ok(Some(secs)),
        AccountState::NewBlock { blocks, until } => {
            c.execute(
                "INSERT INTO lockouts (key, blocks, until) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET blocks = excluded.blocks, until = excluded.until",
                params![key, blocks, until],
            )?;
            c.execute("DELETE FROM login_attempts WHERE key = ?1", [key])?;
            tracing::warn!(
                "account locked for {} s after repeated failures (block {blocks})",
                until - now
            );
            Ok(Some((until - now) as u64))
        }
    }
}

static LAST_PRUNE: AtomicI64 = AtomicI64::new(0);

/// Forget old attempts, old lockouts and dead challenges, at most every 10 min.
fn maybe_prune(c: &Connection, now: i64) -> Result<(), AppError> {
    let last = LAST_PRUNE.load(Ordering::Relaxed);
    if now - last < PRUNE_EVERY
        || LAST_PRUNE
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return Ok(());
    }
    // Address keys only matter within their window; accounts for a day.
    c.execute(
        "DELETE FROM login_attempts
         WHERE at <= ?1
            OR (key LIKE 'ip:%' AND at <= ?2)
            OR (key LIKE 'pre:%' AND at <= ?3)",
        params![
            now - RETENTION,
            now - IP_FAILURES.window,
            now - PRELOGIN_REQUESTS.window
        ],
    )?;
    c.execute("DELETE FROM lockouts WHERE until <= ?1", [now - RETENTION])?;
    c.execute(
        "DELETE FROM challenges WHERE expires <= ?1 OR used = 1",
        [now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_trusted_proxies;

    #[test]
    fn limit_state_sliding_window() {
        let l = Limit {
            max: 3,
            window: 100,
        };
        assert_eq!(l.limit_state(&[], 1000), None);
        assert_eq!(l.limit_state(&[990, 995], 1000), None);
        // Third event at 999: blocked until the oldest (990) leaves at 1090.
        assert_eq!(l.limit_state(&[995, 990, 999], 1000), Some(90));
        // Events outside the window don't count.
        assert_eq!(l.limit_state(&[900, 950, 999], 1000), None);
        assert_eq!(l.limit_state(&[901, 950, 999], 1000), Some(1));
        // More than max: wait until enough have left.
        assert_eq!(l.limit_state(&[910, 920, 930, 940, 950], 1000), Some(30));
        assert_eq!(IP_FAILURES.limit_state(&[0; 19], 1), None);
        assert_eq!(IP_FAILURES.limit_state(&[0; 20], 1), Some(599));
        assert_eq!(PRELOGIN_REQUESTS.limit_state(&[10; 60], 10), Some(60));
    }

    #[test]
    fn account_backoff_schedule() {
        assert_eq!(
            (1..=6).map(backoff).collect::<Vec<_>>(),
            [60, 300, 900, 3600, 3600, 3600]
        );
        let now = 10_000;
        assert_eq!(account_state(4, None, now), AccountState::Open);
        assert_eq!(
            account_state(5, None, now),
            AccountState::NewBlock {
                blocks: 1,
                until: now + 60
            }
        );
        assert_eq!(
            account_state(0, Some((1, now + 42)), now),
            AccountState::Blocked(42)
        );
        assert_eq!(
            account_state(3, Some((1, now - 1)), now),
            AccountState::Open
        );
        assert_eq!(
            account_state(5, Some((2, now - 10)), now),
            AccountState::NewBlock {
                blocks: 3,
                until: now + 900
            }
        );
        assert_eq!(
            account_state(5, Some((9, now - 10)), now),
            AccountState::NewBlock {
                blocks: 10,
                until: now + 3600
            }
        );
        // A day after the last block ended, the backoff starts over.
        assert_eq!(
            account_state(5, Some((4, now - RETENTION)), now),
            AccountState::NewBlock {
                blocks: 1,
                until: now + 60
            }
        );
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        h
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn forwarded_for_only_from_trusted_proxy() {
        let trusted = default_trusted_proxies();
        let xff = headers(&[("x-forwarded-for", "198.51.100.9")]);
        let cf = headers(&[("cf-connecting-ip", "198.51.100.10")]);

        // Untrusted peer: headers ignored.
        assert_eq!(
            client_ip(ip("203.0.113.1"), &xff, &trusted),
            ip("203.0.113.1")
        );
        assert_eq!(
            client_ip(ip("203.0.113.1"), &cf, &trusted),
            ip("203.0.113.1")
        );
        // No trusted proxies configured at all.
        assert_eq!(client_ip(ip("10.0.0.2"), &xff, &[]), ip("10.0.0.2"));

        // Trusted peer: CF-Connecting-IP first, then X-Forwarded-For.
        assert_eq!(
            client_ip(ip("10.0.0.2"), &xff, &trusted),
            ip("198.51.100.9")
        );
        assert_eq!(
            client_ip(ip("10.0.0.2"), &cf, &trusted),
            ip("198.51.100.10")
        );
        let both = headers(&[
            ("x-forwarded-for", "198.51.100.9"),
            ("cf-connecting-ip", "198.51.100.10"),
        ]);
        assert_eq!(
            client_ip(ip("10.0.0.2"), &both, &trusted),
            ip("198.51.100.10")
        );
        // Bad CF header: fall back to X-Forwarded-For.
        let bad_cf = headers(&[
            ("cf-connecting-ip", "nope"),
            ("x-forwarded-for", "198.51.100.9"),
        ]);
        assert_eq!(
            client_ip(ip("10.0.0.2"), &bad_cf, &trusted),
            ip("198.51.100.9")
        );

        // Right-most untrusted entry: a client-supplied left part is ignored.
        let chain = headers(&[("x-forwarded-for", "1.1.1.1, 198.51.100.9, 172.16.0.5")]);
        assert_eq!(
            client_ip(ip("10.0.0.2"), &chain, &trusted),
            ip("198.51.100.9")
        );
        // Several headers are one list, in order.
        let split = headers(&[
            ("x-forwarded-for", "1.1.1.1"),
            ("x-forwarded-for", "198.51.100.9, 10.1.1.1"),
        ]);
        assert_eq!(
            client_ip(ip("10.0.0.2"), &split, &trusted),
            ip("198.51.100.9")
        );
        // Only trusted hops: the farthest one.
        let inner = headers(&[("x-forwarded-for", "192.168.1.4, 10.1.1.1")]);
        assert_eq!(
            client_ip(ip("10.0.0.2"), &inner, &trusted),
            ip("192.168.1.4")
        );
        // Garbage stops the walk at the last trusted hop.
        let junk = headers(&[("x-forwarded-for", "198.51.100.9, junk, 10.1.1.1")]);
        assert_eq!(client_ip(ip("10.0.0.2"), &junk, &trusted), ip("10.1.1.1"));
        // No header: the peer.
        assert_eq!(
            client_ip(ip("10.0.0.2"), &HeaderMap::new(), &trusted),
            ip("10.0.0.2")
        );
        // Ports and IPv6.
        let ported = headers(&[("x-forwarded-for", "198.51.100.9:4711, [2001:db8::1]:443")]);
        assert_eq!(client_ip(ip("::1"), &ported, &trusted), ip("2001:db8::1"));
        // IPv4-mapped peers count as IPv4.
        assert_eq!(
            client_ip(ip("::ffff:10.0.0.2"), &xff, &trusted),
            ip("198.51.100.9")
        );
        assert_eq!(
            client_ip(ip("::ffff:203.0.113.1"), &xff, &trusted),
            ip("203.0.113.1")
        );
    }

    #[test]
    fn address_keys() {
        assert_eq!(Key::Ip(ip("198.51.100.9")).name(), "ip:198.51.100.9");
        assert_eq!(Key::Prelogin(ip("198.51.100.9")).name(), "pre:198.51.100.9");
        assert_eq!(
            Key::Ip(ip("2001:db8:1:2:3:4:5:6")).name(),
            Key::Ip(ip("2001:db8:1:2:ffff::1")).name()
        );
        assert_eq!(
            Key::Ip(ip("2001:db8:1:2::9")).name(),
            "ip:2001:db8:1:2::/64"
        );
        assert_eq!(Key::Ip(ip("::ffff:1.2.3.4")).name(), "ip:1.2.3.4");
        assert_eq!(Key::Account("a@b.c".into()).name(), "acct:a@b.c");
    }

    #[test]
    fn no_verdict_errors() {
        assert!(is_no_verdict(&AppError::RateLimited(1)));
        assert!(is_no_verdict(&AppError::internal("x")));
        assert!(!is_no_verdict(&AppError::TooManyAttempts(5)));
        assert!(!is_no_verdict(&AppError::code(
            opnterm_proto::ErrorCode::InvalidCredentials
        )));
        assert!(!is_no_verdict(&AppError::code(
            opnterm_proto::ErrorCode::TotpInvalid
        )));
    }

    #[test]
    fn reserve_blocks_and_release_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::db::open(dir.path(), &dir.path().join("x.db")).unwrap();
        let now = 1_000_000;
        let acct = [Key::Account("a@b.c".into())];
        let mut last = Vec::new();
        for _ in 0..ACCOUNT_FAILURES {
            last = reserve(&c, &acct, now).unwrap();
        }
        match reserve(&c, &acct, now) {
            Err(AppError::TooManyAttempts(60)) => {}
            other => panic!("{other:?}"),
        }
        // Blocked requests record nothing; the block is stored.
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM login_attempts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        assert!(matches!(
            check(&c, &acct, now + 59),
            Err(AppError::TooManyAttempts(1))
        ));
        assert!(check(&c, &acct, now + 60).is_ok());

        // Released attempts don't count.
        let ipk = [Key::Ip(ip("192.0.2.1"))];
        for _ in 0..50 {
            let ids = reserve(&c, &ipk, now).unwrap();
            release(&c, &ids).unwrap();
        }
        assert!(check(&c, &ipk, now).is_ok());
        assert!(!last.is_empty());
        clear_account(&c, "a@b.c").unwrap();
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM lockouts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }
}
