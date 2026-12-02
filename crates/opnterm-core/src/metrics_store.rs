// SPDX-License-Identifier: GPL-3.0-or-later
//! Device-local Dashboard data: the latest metrics sample of each host and
//! a short activity log. Neither is a record: nothing here is encrypted,
//! synced, in a snapshot or in an export. Samples hold numbers, mount and
//! container names only (no addresses, names or secrets).
//!
//! The sample type lives in `opnterm-metrics`, which depends on this crate,
//! so samples are stored as any serde type (JSON text).

use crate::ids::{HostId, WorkspaceId};
use crate::metrics_history::{HistoryPoint, record_history_in};
use crate::repo::now_ms;
use crate::store::{Store, StoreError};
use rusqlite::params;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

/// How many activity rows are kept; older ones are dropped on insert.
pub const ACTIVITY_KEEP: usize = 500;

/// One entry of the device's activity log.
///
/// `kind` is one of a small fixed set: `host_down`, `host_up`,
/// `connected`, `disconnected`, `transfer`. `detail` is short display text
/// (e.g. "3 files"); it must never hold command output, passwords, keys,
/// prompts, addresses or host names (the host is referenced by id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub workspace: Option<WorkspaceId>,
    pub host: Option<HostId>,
    /// Milliseconds since the epoch.
    pub at_ms: i64,
    /// What happened: `host_down`, `host_up`, `connected`,
    /// `disconnected` or `transfer`.
    pub kind: String,
    /// Short display text; never output, secrets, addresses or names.
    pub detail: Option<String>,
}

/// An activity entry to write (see [`Store::save_samples_logged`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewActivity {
    pub host: Option<HostId>,
    /// One of the fixed kinds (see [`Activity::kind`]), or `hosts_down` /
    /// `hosts_up` for several hosts at once (the detail is their count).
    pub kind: String,
    /// Short display text; never output, secrets, addresses or names.
    pub detail: Option<String>,
}

/// Inserts one activity row stamped `at` (no trimming).
fn insert_activity(
    conn: &rusqlite::Connection,
    ws: Option<WorkspaceId>,
    host: Option<HostId>,
    at: i64,
    kind: &str,
    detail: Option<&str>,
) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO activity(workspace, host, at, kind, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            ws.map(|w| blob(w.0)),
            host.map(|h| blob(h.0)),
            at,
            kind,
            detail
        ],
    )
}

/// Keeps the newest [`ACTIVITY_KEEP`] activity rows.
fn trim_activity(conn: &rusqlite::Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM activity WHERE id NOT IN
            (SELECT id FROM activity ORDER BY id DESC LIMIT ?1)",
        params![ACTIVITY_KEEP as i64],
    )
}

fn blob(id: Uuid) -> Vec<u8> {
    id.as_bytes().to_vec()
}

fn id_of(b: Option<Vec<u8>>) -> Option<Uuid> {
    b.and_then(|b| Uuid::from_slice(&b).ok())
}

impl Store {
    /// Stores `sample` as the latest one of `host`, replacing the previous.
    /// `host` must be the host the sample describes (its own `host` field):
    /// the row is keyed by it, and [`Store::delete_samples_for_host`]
    /// removes by it.
    pub fn save_sample<T: Serialize>(
        &self,
        ws: WorkspaceId,
        host: HostId,
        sample: &T,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(sample).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        self.conn.execute(
            "INSERT OR REPLACE INTO host_metrics(workspace, host, sample) VALUES (?1, ?2, ?3)",
            params![blob(ws.0), blob(host.0), json],
        )?;
        Ok(())
    }

    /// Stores several latest samples of `ws` in one transaction (each as
    /// [`Store::save_sample`] would). Nothing is written if one fails.
    pub fn save_samples<T: Serialize>(
        &self,
        ws: WorkspaceId,
        samples: &[(HostId, &T)],
    ) -> Result<(), StoreError> {
        if samples.is_empty() {
            return Ok(());
        }
        let tx = self.tx()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO host_metrics(workspace, host, sample) VALUES (?1, ?2, ?3)",
            )?;
            for (host, sample) in samples {
                let json = serde_json::to_string(sample)
                    .map_err(|e| StoreError::Corrupt(e.to_string()))?;
                stmt.execute(params![blob(ws.0), blob(host.0), json])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Stores several latest samples of `ws` and adds activity entries
    /// (stamped now), in one transaction; nothing is written if one fails.
    pub fn save_samples_logged<T: Serialize>(
        &self,
        ws: WorkspaceId,
        samples: &[(HostId, &T)],
        activity: &[NewActivity],
    ) -> Result<(), StoreError> {
        self.save_samples_logged_history(ws, samples, activity, &[], now_ms())
    }

    /// [`Store::save_samples_logged`], also adding history points and
    /// thinning those hosts' history at `now_ms` (see
    /// [`Store::record_history`]), all in one transaction.
    pub fn save_samples_logged_history<T: Serialize>(
        &self,
        ws: WorkspaceId,
        samples: &[(HostId, &T)],
        activity: &[NewActivity],
        history: &[(HostId, HistoryPoint)],
        now_ms: i64,
    ) -> Result<(), StoreError> {
        if samples.is_empty() && activity.is_empty() && history.is_empty() {
            return Ok(());
        }
        let tx = self.tx()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO host_metrics(workspace, host, sample) VALUES (?1, ?2, ?3)",
            )?;
            for (host, sample) in samples {
                let json = serde_json::to_string(sample)
                    .map_err(|e| StoreError::Corrupt(e.to_string()))?;
                stmt.execute(params![blob(ws.0), blob(host.0), json])?;
            }
        }
        let update = record_history_in(&tx, &self.compaction(), ws, history, now_ms)?;
        if !activity.is_empty() {
            let at = now_ms;
            for a in activity {
                insert_activity(&tx, Some(ws), a.host, at, &a.kind, a.detail.as_deref())?;
            }
            trim_activity(&tx)?;
        }
        tx.commit()?;
        self.compaction().apply(update);
        Ok(())
    }

    /// The latest sample of every host of `ws`. A row that does not read as
    /// `T` (corrupt, or written by a newer version) is skipped, so one bad
    /// row never hides the others.
    pub fn samples<T: DeserializeOwned>(&self, ws: WorkspaceId) -> Result<Vec<T>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT sample FROM host_metrics WHERE workspace = ?1")?;
        let rows: Vec<String> = stmt
            .query_map(params![blob(ws.0)], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .iter()
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect())
    }

    /// Forgets the sample of a deleted host. Harmless for any other id.
    pub fn delete_samples_for_host(&self, ws: WorkspaceId, host: HostId) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM host_metrics WHERE workspace = ?1 AND host = ?2",
            params![blob(ws.0), blob(host.0)],
        )?;
        Ok(())
    }

    /// Adds an activity entry stamped now, keeping only the newest
    /// [`ACTIVITY_KEEP`] entries.
    ///
    /// `kind` is one of `host_down`, `host_up`, `connected`,
    /// `disconnected`, `transfer`. `detail` is short display text and must
    /// never contain command output, passwords, keys, prompts, addresses or
    /// host names.
    pub fn log_activity(
        &self,
        ws: Option<WorkspaceId>,
        host: Option<HostId>,
        kind: &str,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.tx()?;
        insert_activity(&tx, ws, host, now_ms(), kind, detail)?;
        trim_activity(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// The hosts of `ws` whose latest single-host up/down entry is
    /// `host_down` (their "went down" is in the log and "back up" is not).
    pub fn logged_down(&self, ws: WorkspaceId) -> Result<Vec<HostId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT host, kind FROM activity
             WHERE workspace = ?1 AND host IS NOT NULL AND kind IN ('host_down', 'host_up')
             ORDER BY id",
        )?;
        let rows: Vec<(Option<Vec<u8>>, String)> = stmt
            .query_map(params![blob(ws.0)], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut down: std::collections::HashMap<HostId, bool> = std::collections::HashMap::new();
        for (h, kind) in rows {
            if let Some(h) = id_of(h).map(HostId) {
                down.insert(h, kind == "host_down");
            }
        }
        Ok(down
            .into_iter()
            .filter(|(_, d)| *d)
            .map(|(h, _)| h)
            .collect())
    }

    /// The newest `limit` activity entries, newest first.
    pub fn recent_activity(&self, limit: usize) -> Result<Vec<Activity>, StoreError> {
        self.query_activity(None, limit)
    }

    /// The newest `limit` activity entries of the workspaces `ws` (and
    /// those of no workspace), newest first.
    pub fn recent_activity_in(
        &self,
        ws: &[WorkspaceId],
        limit: usize,
    ) -> Result<Vec<Activity>, StoreError> {
        self.query_activity(Some(ws), limit)
    }

    fn query_activity(
        &self,
        ws: Option<&[WorkspaceId]>,
        limit: usize,
    ) -> Result<Vec<Activity>, StoreError> {
        let filter = match ws {
            None => String::new(),
            Some([]) => "WHERE workspace IS NULL".to_string(),
            Some(list) => {
                let marks: Vec<String> = (2..list.len() + 2).map(|i| format!("?{i}")).collect();
                format!(
                    "WHERE workspace IS NULL OR workspace IN ({})",
                    marks.join(", ")
                )
            }
        };
        let sql = format!(
            "SELECT workspace, host, at, kind, detail FROM activity {filter} \
             ORDER BY id DESC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut args: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Integer(
            limit.min(i64::MAX as usize) as i64,
        )];
        for w in ws.unwrap_or(&[]) {
            args.push(rusqlite::types::Value::Blob(blob(w.0)));
        }
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), |r| {
                Ok(Activity {
                    workspace: id_of(r.get(0)?).map(WorkspaceId),
                    host: id_of(r.get(1)?).map(HostId),
                    at_ms: r.get(2)?,
                    kind: r.get(3)?,
                    detail: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}
