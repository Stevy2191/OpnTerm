// SPDX-License-Identifier: GPL-3.0-or-later
//! Run history (#108): an end-to-end encrypted log of what an account ran.
//!
//! Each device seals an entry with the account's key and stores it under
//! the entry's id. The server keeps only the id, the time the run started,
//! the size and the ciphertext; it never sees kinds, hosts or output. It
//! drops entries older than the admin's [`AdminSettings::history_days`]
//! and, past [`MAX_ACCOUNT_BYTES`] or [`MAX_ACCOUNT_ENTRIES`] for one
//! account, the oldest first.
//!
//! [`AdminSettings::history_days`]: crate::AdminSettings::history_days

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::B64;

/// Days an entry is kept when no admin set it.
pub const DAYS_DEFAULT: u32 = 90;
pub const DAYS_MIN: u32 = 1;
pub const DAYS_MAX: u32 = 365;

/// Largest ciphertext of one entry.
pub const MAX_ENTRY_BYTES: usize = 256 * 1024;
/// The most ciphertext kept for one account; past it the oldest go.
pub const MAX_ACCOUNT_BYTES: u64 = 50 * 1024 * 1024;
/// The most entries kept for one account; past it the oldest go.
pub const MAX_ACCOUNT_ENTRIES: u64 = 20_000;
/// How far ahead of the server's clock an entry's time may be.
pub const MAX_CLOCK_AHEAD_MS: i64 = 24 * 60 * 60 * 1000;

/// Entries in one page when the query gives no `limit`.
pub const DEFAULT_PAGE: u32 = 100;
/// Most entries in one page.
pub const PAGE_MAX_ENTRIES: usize = 500;
/// A page stops at this much ciphertext (always at least one entry).
pub const PAGE_MAX_BYTES: usize = 3 * 1024 * 1024;
/// Largest `PUT` body the server reads (base64 and JSON grow
/// [`MAX_ENTRY_BYTES`] by about 4/3).
pub const PUT_BODY_LIMIT: usize = 512 * 1024;

/// `PUT /v1/history/{id}`: store or replace one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutEntry {
    /// When the run started, in Unix milliseconds. Entries are listed and
    /// dropped by it.
    pub at: i64,
    pub ciphertext: B64,
}

/// One stored entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub at: i64,
    pub ciphertext: B64,
}

/// `GET /v1/history?before=<at>&before_id=<id>&limit=<n>`: newest first.
/// The page starts after (older than) the entry `(before, before_id)`;
/// with neither, at the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageQuery {
    pub before: Option<(i64, Uuid)>,
    pub limit: Option<u32>,
}

impl PageQuery {
    /// The query string, without the `?`.
    pub fn to_query(&self) -> String {
        let mut parts = Vec::new();
        if let Some((at, id)) = self.before {
            parts.push(format!("before={at}"));
            parts.push(format!("before_id={id}"));
        }
        if let Some(l) = self.limit {
            parts.push(format!("limit={l}"));
        }
        parts.join("&")
    }

    /// Reads a query string; `None` when it is not one this API knows
    /// (`before` without `before_id` too).
    pub fn parse(q: &str) -> Option<PageQuery> {
        let mut at = None;
        let mut id = None;
        let mut limit = None;
        for pair in q.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=')?;
            match k {
                "before" => at = Some(v.parse::<i64>().ok()?),
                "before_id" => id = Some(Uuid::parse_str(v).ok()?),
                "limit" => limit = Some(v.parse::<u32>().ok()?),
                _ => return None,
            }
        }
        let before = match (at, id) {
            (Some(a), Some(i)) => Some((a, i)),
            (None, None) => None,
            _ => return None,
        };
        Some(PageQuery { before, limit })
    }
}

/// One page of entries, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// Older entries remain: ask again with the last one as `before`.
    pub more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_query() {
        let id = Uuid::from_u128(7);
        let q = PageQuery {
            before: Some((1_700_000_000_000, id)),
            limit: Some(50),
        };
        assert_eq!(PageQuery::parse(&q.to_query()), Some(q));
        assert_eq!(PageQuery::parse(""), Some(PageQuery::default()));
        assert_eq!(PageQuery::parse("before=5"), None);
        assert_eq!(PageQuery::parse("limit=x"), None);
        assert_eq!(PageQuery::parse("other=1"), None);
    }
}
