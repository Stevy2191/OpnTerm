// SPDX-License-Identifier: GPL-3.0-or-later
//! Device-local Dashboard data: the latest metrics sample of each host and
//! a short activity log. Neither is a record: nothing here is encrypted,
//! synced, in a snapshot or in an export. Samples hold numbers, mount and
//! container names only (no addresses, names or secrets).
//!
//! The sample type lives in `opnterm-metrics`, which depends on this crate,
//! so samples are stored as any serde type (JSON text).

use crate::ids::{HostId, WorkspaceId};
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
        tx.execute(
            "INSERT INTO activity(workspace, host, at, kind, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ws.map(|w| blob(w.0)),
                host.map(|h| blob(h.0)),
                now_ms(),
                kind,
                detail
            ],
        )?;
        tx.execute(
            "DELETE FROM activity WHERE id NOT IN
                (SELECT id FROM activity ORDER BY id DESC LIMIT ?1)",
            params![ACTIVITY_KEEP as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The newest `limit` activity entries, newest first.
    pub fn recent_activity(&self, limit: usize) -> Result<Vec<Activity>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT workspace, host, at, kind, detail FROM activity ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.min(i64::MAX as usize) as i64], |r| {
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
