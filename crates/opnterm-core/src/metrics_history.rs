// SPDX-License-Identifier: GPL-3.0-or-later
//! Device-local metrics history for the host Metrics page: one row of
//! whole-host figures per point, thinned out with age ([`downsample`]), and
//! the latest full host detail of each host so the page opens offline.
//!
//! Like `metrics_store.rs`, nothing here is a record: it is never
//! encrypted, synced, in a snapshot or in an export. History rows hold
//! numbers only. Login records live only in the latest detail, never here.

use crate::ids::{HostId, WorkspaceId};
use crate::store::{Store, StoreError};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Raw points are kept this long (ms).
pub const RAW_FOR_MS: i64 = 60 * 60 * 1000;
/// Then one average per [`MINUTE_MS`] until this age (ms).
pub const MINUTE_AVERAGES_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// Then one average per [`TEN_MINUTES_MS`] until this age (ms); older
/// points are dropped.
pub const KEEP_FOR_MS: i64 = 7 * 24 * 60 * 60 * 1000;
pub const MINUTE_MS: i64 = 60 * 1000;
pub const TEN_MINUTES_MS: i64 = 10 * 60 * 1000;

/// Whole-host figures at one moment. Every figure is optional: a 60 s
/// Dashboard probe has no network or disk throughput, and any source may
/// be unreadable on a host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct HistoryPoint {
    /// Unix time in milliseconds (a bucket's start for an average).
    pub at_ms: i64,
    /// Busy CPU share, 0–100.
    pub cpu: Option<f32>,
    pub mem_used_kib: Option<u64>,
    pub mem_total_kib: Option<u64>,
    /// Summed over the host's filesystems (as the Dashboard's disk total).
    pub disk_used_kib: Option<u64>,
    pub disk_total_kib: Option<u64>,
    /// Network throughput in bytes per second.
    pub net_in_bps: Option<u64>,
    pub net_out_bps: Option<u64>,
    /// Disk throughput in bytes per second.
    pub disk_read_bps: Option<u64>,
    pub disk_write_bps: Option<u64>,
}

impl HistoryPoint {
    /// The point with any non-finite or out-of-range CPU figure removed,
    /// so nothing that cannot be stored or drawn gets through.
    pub fn sanitized(mut self) -> Self {
        self.cpu = self
            .cpu
            .filter(|c| c.is_finite())
            .map(|c| c.clamp(0.0, 100.0));
        self
    }
}

/// Which tier a point falls in at `now_ms`, by its bucket: a bucket moves
/// to a coarser tier only once all of it is old enough, so it is averaged
/// once, with all its points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Tier {
    Raw,
    /// The start of its one-minute bucket.
    Minute(i64),
    /// The start of its ten-minute bucket.
    TenMinutes(i64),
}

fn bucket(at: i64, size: i64) -> i64 {
    at.div_euclid(size).saturating_mul(size)
}

/// The oldest time kept at `now_ms`: the first ten-minute boundary at
/// most [`KEEP_FOR_MS`] old, so no average is stamped older than that.
fn keep_from(now_ms: i64) -> i64 {
    bucket(
        now_ms
            .saturating_sub(KEEP_FOR_MS)
            .saturating_add(TEN_MINUTES_MS - 1),
        TEN_MINUTES_MS,
    )
}

fn tier(at: i64, now_ms: i64) -> Option<Tier> {
    if at < keep_from(now_ms) {
        return None;
    }
    let ten = bucket(at, TEN_MINUTES_MS);
    if ten.saturating_add(TEN_MINUTES_MS) <= now_ms.saturating_sub(MINUTE_AVERAGES_FOR_MS) {
        return Some(Tier::TenMinutes(ten));
    }
    let minute = bucket(at, MINUTE_MS);
    if minute.saturating_add(MINUTE_MS) <= now_ms.saturating_sub(RAW_FOR_MS) {
        return Some(Tier::Minute(minute));
    }
    Some(Tier::Raw)
}

/// The thinning rule, at `now_ms`: points of the last hour are kept as
/// they are; older ones become one average per minute up to a day, then
/// one average per ten minutes up to seven days; anything older is
/// dropped (from the first ten-minute boundary inside the seven days). An
/// average is stamped at its bucket's start, and each figure is the mean
/// of the points that have it (missing if none has it); a ten-minute
/// average made from minute averages weighs each minute equally.
///
/// Pure and idempotent: applying it again to its own result at the same
/// `now_ms` changes nothing. The result is sorted by time.
pub fn downsample(points: &[HistoryPoint], now_ms: i64) -> Vec<HistoryPoint> {
    let mut raw = Vec::new();
    let mut groups: std::collections::BTreeMap<i64, Vec<&HistoryPoint>> = Default::default();
    for p in points {
        match tier(p.at_ms, now_ms) {
            None => {}
            Some(Tier::Raw) => raw.push(*p),
            Some(Tier::Minute(start) | Tier::TenMinutes(start)) => {
                groups.entry(start).or_default().push(p)
            }
        }
    }
    let mut out: Vec<HistoryPoint> = groups
        .into_iter()
        .map(|(start, ps)| average(start, &ps))
        .chain(raw)
        .collect();
    out.sort_by_key(|p| p.at_ms);
    out
}

fn average(at_ms: i64, ps: &[&HistoryPoint]) -> HistoryPoint {
    fn mean_u64(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
        let (mut sum, mut n) = (0u128, 0u128);
        for v in values.flatten() {
            sum = sum.saturating_add(v as u128);
            n += 1;
        }
        (n > 0).then(|| u64::try_from(sum / n).unwrap_or(u64::MAX))
    }
    let cpu = {
        let (mut sum, mut n) = (0f64, 0u32);
        for c in ps.iter().filter_map(|p| p.cpu).filter(|c| c.is_finite()) {
            sum += c as f64;
            n += 1;
        }
        (n > 0)
            .then(|| (sum / n as f64) as f32)
            .filter(|c| c.is_finite())
    };
    HistoryPoint {
        at_ms,
        cpu,
        mem_used_kib: mean_u64(ps.iter().map(|p| p.mem_used_kib)),
        mem_total_kib: mean_u64(ps.iter().map(|p| p.mem_total_kib)),
        disk_used_kib: mean_u64(ps.iter().map(|p| p.disk_used_kib)),
        disk_total_kib: mean_u64(ps.iter().map(|p| p.disk_total_kib)),
        net_in_bps: mean_u64(ps.iter().map(|p| p.net_in_bps)),
        net_out_bps: mean_u64(ps.iter().map(|p| p.net_out_bps)),
        disk_read_bps: mean_u64(ps.iter().map(|p| p.disk_read_bps)),
        disk_write_bps: mean_u64(ps.iter().map(|p| p.disk_write_bps)),
    }
    .sanitized()
}

fn blob(id: uuid::Uuid) -> Vec<u8> {
    id.as_bytes().to_vec()
}

/// SQLite integers are signed: larger figures are stored as `i64::MAX`.
fn int(v: Option<u64>) -> Option<i64> {
    v.map(|v| i64::try_from(v).unwrap_or(i64::MAX))
}

fn uint(v: Option<i64>) -> Option<u64> {
    v.and_then(|v| u64::try_from(v).ok())
}

const INSERT_POINT: &str = "INSERT OR REPLACE INTO metrics_history(workspace, host, at, cpu, \
    mem_used, mem_total, disk_used, disk_total, net_in, net_out, disk_read, disk_write) \
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";

const READ_POINTS: &str = "SELECT at, cpu, mem_used, mem_total, disk_used, disk_total, \
    net_in, net_out, disk_read, disk_write FROM metrics_history \
    WHERE workspace = ?1 AND host = ?2 AND at >= ?3 AND at < ?4 ORDER BY at";

fn insert_point(
    tx: &Transaction<'_>,
    ws: &[u8],
    host: &[u8],
    p: &HistoryPoint,
) -> rusqlite::Result<usize> {
    let p = p.sanitized();
    tx.prepare_cached(INSERT_POINT)?.execute(params![
        ws,
        host,
        p.at_ms,
        p.cpu.map(f64::from),
        int(p.mem_used_kib),
        int(p.mem_total_kib),
        int(p.disk_used_kib),
        int(p.disk_total_kib),
        int(p.net_in_bps),
        int(p.net_out_bps),
        int(p.disk_read_bps),
        int(p.disk_write_bps),
    ])
}

fn read_points(
    tx: &rusqlite::Connection,
    ws: &[u8],
    host: &[u8],
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<HistoryPoint>> {
    let mut stmt = tx.prepare_cached(READ_POINTS)?;
    stmt.query_map(params![ws, host, from_ms, to_ms], |r| {
        Ok(HistoryPoint {
            at_ms: r.get(0)?,
            cpu: r
                .get::<_, Option<f64>>(1)?
                .map(|c| c as f32)
                .filter(|c| c.is_finite()),
            mem_used_kib: uint(r.get(2)?),
            mem_total_kib: uint(r.get(3)?),
            disk_used_kib: uint(r.get(4)?),
            disk_total_kib: uint(r.get(5)?),
            net_in_bps: uint(r.get(6)?),
            net_out_bps: uint(r.get(7)?),
            disk_read_bps: uint(r.get(8)?),
            disk_write_bps: uint(r.get(9)?),
        })
    })?
    .collect()
}

/// Most hosts compacted in one write; the others wait for a later write
/// (any write of their workspace, oldest waiting first), so a burst
/// (startup, waking up, hundreds of hosts in one tick) stays short. A host
/// is compacted at most once a minute (when a boundary moved), and searched
/// only from its last boundary.
///
/// A pass rewrites at most an hour of rows, and a write stops compacting
/// once it read about 500 rows to rewrite.
///
/// Measured with the `burst_timing` test (release build, in-memory store,
/// 500 hosts with a day of history each, a point for all 500 in every
/// write): about 8 ms median and 11–14 ms slowest per write while the
/// backlog is worked off, about 4 ms once it is (mostly the 500 inserts),
/// under 1 ms for a write with one point.
pub const COMPACTIONS_PER_WRITE: usize = 16;

/// Of [`COMPACTIONS_PER_WRITE`], most hosts searched from their oldest row
/// (not compacted since the store opened).
pub const FULL_COMPACTIONS_PER_WRITE: usize = 4;

type HostKey = (WorkspaceId, HostId);

/// What compaction remembers between writes, in memory only (a new store
/// starts empty, which is always correct, only slower once).
#[derive(Debug, Default)]
pub(crate) struct Compaction {
    /// Per host, the end boundary of each pass's last run: rows below it
    /// were settled then.
    done: HashMap<HostKey, [i64; 2]>,
    /// Hosts with new points not compacted yet (over the budget).
    pending: BTreeSet<HostKey>,
}

/// What a write changes in [`Compaction`], applied once it committed.
#[derive(Debug, Default)]
pub(crate) struct CompactionUpdate {
    done: Vec<(HostKey, [i64; 2])>,
    pending: Vec<HostKey>,
}

impl Compaction {
    pub(crate) fn apply(&mut self, update: CompactionUpdate) {
        for (key, ends) in update.done {
            self.pending.remove(&key);
            self.done.insert(key, ends);
        }
        self.pending.extend(update.pending);
    }

    fn forget_host(&mut self, key: HostKey) {
        self.done.remove(&key);
        self.pending.remove(&key);
    }

    fn forget_workspace(&mut self, ws: WorkspaceId) {
        self.done.retain(|(w, _), _| *w != ws);
        self.pending.retain(|(w, _)| *w != ws);
    }
}

/// The end boundaries of the two compaction passes at `now_ms`: rows that
/// became minute averages, then rows that became ten-minute ones. The
/// seven-day limit moves with the second (both are whole ten minutes).
fn pass_ends(now_ms: i64) -> [i64; 2] {
    [
        bucket(now_ms.saturating_sub(RAW_FOR_MS), MINUTE_MS),
        bucket(
            now_ms.saturating_sub(MINUTE_AVERAGES_FOR_MS),
            TEN_MINUTES_MS,
        ),
    ]
}

/// Thins one host's history at `now_ms` by [`downsample`], touching only
/// the rows that still need it: each pass starts at the oldest row not yet
/// on its tier's bucket boundary (searched from `since`, the pass's last
/// boundary less ten minutes, when known) and ends at a boundary, so every
/// bucket it averages is read whole. Returns the passes' boundaries.
fn compact(
    tx: &Transaction<'_>,
    ws: &[u8],
    host: &[u8],
    now_ms: i64,
    since: Option<[i64; 2]>,
) -> rusqlite::Result<([i64; 2], usize)> {
    tx.prepare_cached(
        "DELETE FROM metrics_history WHERE workspace = ?1 AND host = ?2 AND at < ?3",
    )?
    .execute(params![ws, host, keep_from(now_ms)])?;
    let mut ends = pass_ends(now_ms);
    let mut rewritten = 0;
    for (i, size) in [MINUTE_MS, TEN_MINUTES_MS].into_iter().enumerate() {
        let end = ends[i];
        let lo = since.map_or(i64::MIN, |s| s[i].saturating_sub(TEN_MINUTES_MS));
        let oldest: Option<i64> = tx
            .prepare_cached(
                "SELECT at FROM metrics_history
                 WHERE workspace = ?1 AND host = ?2 AND at >= ?3 AND at < ?4 AND at % ?5 != 0
                 ORDER BY at LIMIT 1",
            )?
            .query_row(params![ws, host, lo, end, size], |r| r.get(0))
            .optional()?;
        let Some(oldest) = oldest else { continue };
        // Ten-minute aligned, so a ten-minute bucket is never cut either.
        let start = bucket(oldest, TEN_MINUTES_MS);
        // At most an hour of rows per pass: the rest is settled by later
        // writes (this pass's boundary is then where it stopped).
        let stop = end.min(start.saturating_add(MAX_SPAN_MS));
        ends[i] = stop;
        let rows = read_points(tx, ws, host, start, stop)?;
        rewritten += rows.len();
        let kept = downsample(&rows, now_ms);
        if kept == rows {
            continue;
        }
        tx.prepare_cached(
            "DELETE FROM metrics_history
             WHERE workspace = ?1 AND host = ?2 AND at >= ?3 AND at < ?4",
        )?
        .execute(params![ws, host, start, stop])?;
        for p in &kept {
            insert_point(tx, ws, host, p)?;
        }
    }
    Ok((ends, rewritten))
}

/// Most time one compaction pass rewrites (whole ten minutes).
const MAX_SPAN_MS: i64 = 60 * 60 * 1000;

/// Once a write has read this many rows to rewrite, the remaining hosts
/// wait for a later write.
const ROWS_PER_WRITE: usize = 500;

/// Adds history points and thins the history of the hosts they belong to
/// (and of hosts of `ws` left over from earlier writes), inside `tx` (the
/// caller's transaction). The returned update is for [`Compaction`] once
/// `tx` committed.
pub(crate) fn record_history_in(
    tx: &Transaction<'_>,
    state: &Compaction,
    ws: WorkspaceId,
    points: &[(HostId, HistoryPoint)],
    now_ms: i64,
) -> rusqlite::Result<CompactionUpdate> {
    let mut update = CompactionUpdate::default();
    let wsb = blob(ws.0);
    if points.is_empty() {
        return Ok(update);
    }
    let current = pass_ends(now_ms);
    // Hosts waiting from earlier writes go first, so none waits forever.
    let mut hosts: Vec<HostId> = state
        .pending
        .iter()
        .filter(|(w, _)| *w == ws)
        .map(|(_, h)| *h)
        .collect();
    let mut seen: HashSet<HostId> = hosts.iter().copied().collect();
    let mut late: HashSet<HostId> = HashSet::new();
    for (host, p) in points {
        insert_point(tx, &wsb, &blob(host.0), p)?;
        if seen.insert(*host) {
            hosts.push(*host);
        }
        if p.at_ms < current[0] {
            late.insert(*host);
        }
    }
    let (mut left, mut full_left) = (COMPACTIONS_PER_WRITE, FULL_COMPACTIONS_PER_WRITE);
    let mut rows_left = ROWS_PER_WRITE;
    for host in hosts {
        let key = (ws, host);
        let since = state.done.get(&key).copied();
        // Nothing became old enough since the last run (the boundaries
        // move once a minute), and new points are never that old.
        if since == Some(current) && !late.contains(&host) {
            continue;
        }
        if left == 0 || rows_left == 0 || (since.is_none() && full_left == 0) {
            update.pending.push(key);
            continue;
        }
        left -= 1;
        if since.is_none() {
            full_left -= 1;
        }
        let (ends, rows) = compact(tx, &wsb, &blob(host.0), now_ms, since)?;
        rows_left = rows_left.saturating_sub(rows);
        update.done.push((key, ends));
        if ends != current {
            // Stopped after an hour of rows: carries on with later writes.
            update.pending.push(key);
        }
    }
    Ok(update)
}

/// Host ids that have rows in `table` for workspace `ws`, found by walking
/// the `(workspace, host, ...)` key one host at a time.
fn hosts_in(conn: &rusqlite::Connection, table: &str, ws: &[u8]) -> rusqlite::Result<Vec<Vec<u8>>> {
    let sql = format!(
        "WITH RECURSIVE h(host) AS (
            SELECT MIN(host) FROM {table} WHERE workspace = ?1
            UNION ALL
            SELECT (SELECT MIN(host) FROM {table} WHERE workspace = ?1 AND host > h.host)
            FROM h WHERE h.host IS NOT NULL
         ) SELECT host FROM h WHERE host IS NOT NULL"
    );
    conn.prepare_cached(&sql)?
        .query_map(params![ws], |r| r.get(0))?
        .collect()
}

impl Store {
    /// Adds history points of hosts of `ws` and thins those hosts' history
    /// at `now_ms` ([`downsample`]), in one transaction. A point at the
    /// same time as a stored one replaces it.
    pub fn record_history(
        &self,
        ws: WorkspaceId,
        points: &[(HostId, HistoryPoint)],
        now_ms: i64,
    ) -> Result<(), StoreError> {
        if points.is_empty() {
            return Ok(());
        }
        let tx = self.tx()?;
        let update = record_history_in(&tx, &self.compaction(), ws, points, now_ms)?;
        tx.commit()?;
        self.compaction().apply(update);
        Ok(())
    }

    pub(crate) fn compaction(&self) -> std::sync::MutexGuard<'_, Compaction> {
        self.compaction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Drops every history row past the seven days ([`downsample`]'s
    /// limit), for all hosts, including those that get no new points (a
    /// host whose metrics were turned off, a locked workspace). Run at
    /// unlock and about hourly; returns how many rows went.
    pub fn sweep_history(&self, now_ms: i64) -> Result<usize, StoreError> {
        Ok(self.conn.execute(
            "DELETE FROM metrics_history WHERE at < ?1",
            params![keep_from(now_ms)],
        )?)
    }

    /// Drops the device-local metrics of `ws` (latest samples, history and
    /// latest detail) of hosts not in `live`: hosts deleted elsewhere and
    /// removed by a sync. Cheap: it walks the hosts that have rows, not
    /// the rows. Returns how many hosts were dropped.
    pub fn prune_metrics(
        &self,
        ws: WorkspaceId,
        live: &HashSet<HostId>,
    ) -> Result<usize, StoreError> {
        let wsb = blob(ws.0);
        let mut gone: Vec<Vec<u8>> = Vec::new();
        for table in ["host_metrics", "metrics_history", "host_detail_latest"] {
            for h in hosts_in(&self.conn, table, &wsb)? {
                let known = uuid::Uuid::from_slice(&h)
                    .map(|u| live.contains(&HostId(u)))
                    .unwrap_or(false);
                if !known && !gone.contains(&h) {
                    gone.push(h);
                }
            }
        }
        if gone.is_empty() {
            return Ok(0);
        }
        let tx = self.tx()?;
        for h in &gone {
            for table in ["host_metrics", "metrics_history", "host_detail_latest"] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE workspace = ?1 AND host = ?2"),
                    params![wsb, h],
                )?;
            }
        }
        tx.commit()?;
        let mut state = self.compaction();
        for h in &gone {
            if let Ok(u) = uuid::Uuid::from_slice(h) {
                state.forget_host((ws, HostId(u)));
            }
        }
        Ok(gone.len())
    }

    /// Forgets what compaction remembers about the hosts of `ws` (after
    /// the workspace was removed).
    pub(crate) fn forget_compaction(&self, ws: WorkspaceId) {
        self.compaction().forget_workspace(ws);
    }

    /// The history of `host` from `from_ms` (included) to `to_ms`
    /// (excluded), oldest first.
    pub fn history(
        &self,
        ws: WorkspaceId,
        host: HostId,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<HistoryPoint>, StoreError> {
        Ok(read_points(
            &self.conn,
            &blob(ws.0),
            &blob(host.0),
            from_ms,
            to_ms,
        )?)
    }

    /// Stores `detail` (taken at `at_ms`) as the latest full detail of
    /// `host`, replacing the previous one.
    pub fn save_host_detail<T: Serialize>(
        &self,
        ws: WorkspaceId,
        host: HostId,
        at_ms: i64,
        detail: &T,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(detail).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        self.conn.execute(
            "INSERT OR REPLACE INTO host_detail_latest(workspace, host, at, detail)
             VALUES (?1, ?2, ?3, ?4)",
            params![blob(ws.0), blob(host.0), at_ms, json],
        )?;
        Ok(())
    }

    /// The latest full detail of `host` with when it was taken, if one is
    /// stored and reads as `T` (a corrupt or newer row reads as none).
    pub fn host_detail<T: DeserializeOwned>(
        &self,
        ws: WorkspaceId,
        host: HostId,
    ) -> Result<Option<(i64, T)>, StoreError> {
        let row: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT at, detail FROM host_detail_latest WHERE workspace = ?1 AND host = ?2",
                params![blob(ws.0), blob(host.0)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(at, json)| Some((at, serde_json::from_str(&json).ok()?))))
    }

    /// A read-only view of this database for reads off the UI thread
    /// (`None` for an in-memory store). Opening it is cheap.
    pub fn history_reader(&self) -> Option<HistoryReader> {
        self.conn
            .path()
            .filter(|p| !p.is_empty())
            .map(|p| HistoryReader {
                path: std::path::PathBuf::from(p),
            })
    }

    /// Forgets the history and latest detail of a deleted host. Harmless
    /// for any other id.
    pub fn delete_history_for_host(&self, ws: WorkspaceId, host: HostId) -> Result<(), StoreError> {
        let (ws_id, host_id) = (ws, host);
        let tx = self.tx()?;
        let (ws, host) = (blob(ws.0), blob(host.0));
        for table in ["metrics_history", "host_detail_latest"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE workspace = ?1 AND host = ?2"),
                params![ws, host],
            )?;
        }
        tx.commit()?;
        self.compaction().forget_host((ws_id, host_id));
        Ok(())
    }
}

/// Reads metrics history and the latest detail through its own read-only
/// connection, so a Metrics page can read them on another thread. It never
/// writes; each read opens and closes a connection.
#[derive(Clone, Debug)]
pub struct HistoryReader {
    path: std::path::PathBuf,
}

impl HistoryReader {
    fn conn(&self) -> rusqlite::Result<rusqlite::Connection> {
        rusqlite::Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }

    /// As [`Store::history`].
    pub fn history(
        &self,
        ws: WorkspaceId,
        host: HostId,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<HistoryPoint>, StoreError> {
        let conn = self.conn()?;
        Ok(read_points(
            &conn,
            &blob(ws.0),
            &blob(host.0),
            from_ms,
            to_ms,
        )?)
    }

    /// As [`Store::host_detail`].
    pub fn host_detail<T: DeserializeOwned>(
        &self,
        ws: WorkspaceId,
        host: HostId,
    ) -> Result<Option<(i64, T)>, StoreError> {
        let conn = self.conn()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT at, detail FROM host_detail_latest WHERE workspace = ?1 AND host = ?2",
                params![blob(ws.0), blob(host.0)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(at, json)| Some((at, serde_json::from_str(&json).ok()?))))
    }
}
