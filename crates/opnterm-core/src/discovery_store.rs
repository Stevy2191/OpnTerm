// SPDX-License-Identifier: GPL-3.0-or-later
//! Device-local Discovery data: the networks this computer has scanned and
//! the devices seen on each. Nothing here is a record: it is not encrypted,
//! synced, in a snapshot, a backup or an export. It leaves the computer
//! only when the user exports a table to CSV or JSON.
//!
//! Devices are stored as any serde type (JSON text) keyed by a string the
//! caller chooses; the inventory logic lives in `opnterm-state`.
//!
//! The Discovery tab reads and writes through a [`DiscoveryDb`], a
//! connection of its own opened on a worker thread, so nothing here runs on
//! the UI thread. Writes take the write lock up front (`BEGIN IMMEDIATE`),
//! and both connections wait for each other (SQLite's busy timeout).

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::store::{Store, StoreError};

/// The `user_version` that added the Discovery tables.
pub const DISCOVERY_SINCE: u32 = 5;

/// How long a write waits for the other connection's write to finish.
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// A remembered network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkRow {
    pub id: i64,
    /// Its subnet: `192.168.1.0/24`.
    pub subnet: String,
    /// The MAC address of its gateway (lower case), when known.
    pub gateway_mac: Option<String>,
    /// The Wi-Fi network's name, when known.
    pub wifi: Option<String>,
    /// The user's name for it.
    pub name: Option<String>,
    /// Milliseconds since the epoch.
    pub first_seen: i64,
    pub last_seen: i64,
    /// How many devices are remembered on it.
    pub devices: usize,
}

/// A connection to the store for Discovery data (see the module docs).
pub struct DiscoveryDb {
    conn: Connection,
}

fn json<T: Serialize>(v: &T) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError::Corrupt(e.to_string()))
}

impl Store {
    /// Where a [`DiscoveryDb`] opens this store; `None` for a store in
    /// memory (tests).
    pub fn discovery_path(&self) -> Option<PathBuf> {
        self.conn
            .path()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    }
}

impl DiscoveryDb {
    /// Opens the store at `path`, which [`Store::open`] has brought up to
    /// date (it never migrates: a store without the tables is an error).
    pub fn open(path: &Path) -> Result<DiscoveryDb, StoreError> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < DISCOVERY_SINCE {
            return Err(StoreError::Corrupt(
                "the store has no Discovery tables yet".into(),
            ));
        }
        // Wait for the app's own connection rather than fail at once.
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // Cleared history is overwritten, not just unlinked.
        conn.pragma_update(None, "secure_delete", true)?;
        Ok(DiscoveryDb { conn })
    }

    fn write(&self) -> Result<rusqlite::Transaction<'_>, StoreError> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    /// Every remembered network, the most recently seen first.
    pub fn networks(&self) -> Result<Vec<NetworkRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT n.id, n.subnet, n.gateway_mac, n.wifi, n.name, n.first_seen, n.last_seen,
                    (SELECT COUNT(*) FROM discovery_devices d WHERE d.network = n.id)
             FROM discovery_networks n ORDER BY n.last_seen DESC, n.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(NetworkRow {
                id: r.get(0)?,
                subnet: r.get(1)?,
                gateway_mac: r.get(2)?,
                wifi: r.get(3)?,
                name: r.get(4)?,
                first_seen: r.get(5)?,
                last_seen: r.get(6)?,
                devices: r.get::<_, i64>(7)?.max(0) as usize,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One network, if it is remembered.
    pub fn network(&self, id: i64) -> Result<Option<NetworkRow>, StoreError> {
        Ok(self.networks()?.into_iter().find(|n| n.id == id))
    }

    /// Remembers a new network, seen at `now`; its id.
    pub fn add_network(
        &self,
        subnet: &str,
        gateway_mac: Option<&str>,
        wifi: Option<&str>,
        now: i64,
    ) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO discovery_networks(subnet, gateway_mac, wifi, first_seen, last_seen)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![subnet, gateway_mac, wifi, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Gives a network the user's name (`None`: none). Unknown ids are
    /// ignored.
    pub fn rename_network(&self, id: i64, name: Option<&str>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE discovery_networks SET name = ?1 WHERE id = ?2",
            params![name, id],
        )?;
        Ok(())
    }

    /// The devices remembered on a network, by key. Rows that no longer
    /// read as `T` are left out.
    pub fn devices<T: DeserializeOwned>(
        &self,
        network: i64,
    ) -> Result<Vec<(String, T)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, data FROM discovery_devices WHERE network = ?1 ORDER BY key")?;
        let rows = stmt.query_map(params![network], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, data) = row?;
            if let Ok(v) = serde_json::from_str(&data) {
                out.push((key, v));
            }
        }
        Ok(out)
    }

    /// Stores what a scan of a network learned, in one transaction: the
    /// network was seen at `now` (with its gateway MAC and Wi-Fi name,
    /// when known), `devices` are written (replacing those keys) and
    /// `removed` keys are dropped. Nothing is written if one fails, or if
    /// the network is not remembered (it was cleared meanwhile).
    pub fn save_scan<T: Serialize>(
        &self,
        network: i64,
        gateway_mac: Option<&str>,
        wifi: Option<&str>,
        now: i64,
        devices: &[(String, &T)],
        removed: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.write()?;
        let known = tx.execute(
            "UPDATE discovery_networks SET last_seen = MAX(last_seen, ?1),
                 gateway_mac = COALESCE(?2, gateway_mac), wifi = COALESCE(?3, wifi)
             WHERE id = ?4",
            params![now, gateway_mac, wifi, network],
        )?;
        if known == 0 {
            return Err(StoreError::Corrupt(format!(
                "no remembered network {network}"
            )));
        }
        {
            let mut put = tx.prepare(
                "INSERT OR REPLACE INTO discovery_devices(network, key, data) VALUES (?1, ?2, ?3)",
            )?;
            for (key, d) in devices {
                put.execute(params![network, key, json(d)?])?;
            }
            let mut del =
                tx.prepare("DELETE FROM discovery_devices WHERE network = ?1 AND key = ?2")?;
            for key in removed {
                del.execute(params![network, key])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Writes one device of a network (replacing that key).
    pub fn save_device<T: Serialize>(
        &self,
        network: i64,
        key: &str,
        device: &T,
    ) -> Result<(), StoreError> {
        self.save_scan::<T>(network, None, None, i64::MIN, &[(key.into(), device)], &[])
    }

    /// One device of a network, if remembered and readable as `T`.
    pub fn device<T: DeserializeOwned>(
        &self,
        network: i64,
        key: &str,
    ) -> Result<Option<T>, StoreError> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM discovery_devices WHERE network = ?1 AND key = ?2",
                params![network, key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    /// Forgets a network and everything seen on it.
    pub fn clear_network(&self, id: i64) -> Result<(), StoreError> {
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM discovery_devices WHERE network = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM discovery_networks WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets every network and device.
    pub fn clear_all(&self) -> Result<(), StoreError> {
        let tx = self.write()?;
        tx.execute_batch("DELETE FROM discovery_devices; DELETE FROM discovery_networks;")?;
        tx.commit()?;
        Ok(())
    }
}
