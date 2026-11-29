// SPDX-License-Identifier: GPL-3.0-or-later
//! Workspace-scoped repository: JSON payloads encrypted per record.
use crate::ids::WorkspaceId;
use crate::model::{Credential, Folder, Host, HostSettings};
use crate::store::{RECORD_FORMAT, RecordKind, Store, StoreError, uuid_from_blob};
use opnterm_vault::UnlockedVault;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Namespace for deterministic known-host record ids (UUIDv5).
const KNOWN_HOST_NAMESPACE: Uuid = Uuid::from_u128(0x6f70_6e74_6572_6d2d_6b6e_6f77_6e68_6f73);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

impl KnownHostEntry {
    /// Stable record id derived from `host:port:algorithm` (lowercased).
    pub fn record_id(&self) -> Uuid {
        let key = format!("{}:{}:{}", self.host, self.port, self.algorithm).to_lowercase();
        Uuid::new_v5(&KNOWN_HOST_NAMESPACE, key.as_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorkspaceSnapshot {
    pub folders: Vec<Folder>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub known_hosts: Vec<KnownHostEntry>,
}

pub struct WorkspaceRepo<'a> {
    pub store: &'a Store,
    pub vault: &'a UnlockedVault,
    pub workspace: WorkspaceId,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl WorkspaceRepo<'_> {
    fn ws_blob(&self) -> [u8; 16] {
        *self.workspace.0.as_bytes()
    }

    fn save<T: Serialize>(&self, kind: RecordKind, id: Uuid, value: &T) -> Result<(), StoreError> {
        let json = serde_json::to_vec(value).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        let tx = self.store.tx()?;
        let existing: Option<(i64, String)> = tx
            .query_row(
                "SELECT version, kind FROM records WHERE id = ?1 AND workspace = ?2",
                params![id.as_bytes().as_slice(), self.ws_blob().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((_, k)) = &existing
            && k != kind.as_str()
        {
            return Err(StoreError::Corrupt(format!("record {id} has kind {k}")));
        }
        let version = existing.map_or(1, |(v, _)| v as u64 + 1);
        let ct = self.vault.encrypt_item(id, version, &json);
        let changed = tx.execute(
            "INSERT INTO records(id, workspace, kind, version, format, ciphertext, updated_at, deleted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version, format = excluded.format,
               ciphertext = excluded.ciphertext, updated_at = excluded.updated_at, deleted = 0
             WHERE records.workspace = excluded.workspace",
            params![
                id.as_bytes().as_slice(),
                self.ws_blob().as_slice(),
                kind.as_str(),
                version as i64,
                RECORD_FORMAT,
                ct,
                now()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!(
                "record id {id} belongs to another workspace"
            )));
        }
        tx.commit()?;
        Ok(())
    }

    fn load<T: DeserializeOwned>(&self, kind: RecordKind) -> Result<Vec<T>, StoreError> {
        let mut stmt = self.store.conn.prepare(
            "SELECT id, version, format, ciphertext FROM records
             WHERE workspace = ?1 AND kind = ?2 AND deleted = 0 ORDER BY id",
        )?;
        let rows: Vec<(Vec<u8>, i64, i64, Vec<u8>)> = stmt
            .query_map(params![self.ws_blob().as_slice(), kind.as_str()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        // Refuse newer formats before decrypting anything.
        for (_, _, format, _) in &rows {
            if *format > RECORD_FORMAT as i64 {
                return Err(StoreError::NewerFormat {
                    found: (*format).min(u16::MAX as i64) as u16,
                    supported: RECORD_FORMAT,
                });
            }
        }
        let mut out = Vec::with_capacity(rows.len());
        for (id, version, _, ct) in rows {
            let id = uuid_from_blob(&id)?;
            let plain = self.vault.decrypt_item(id, version as u64, &ct)?;
            out.push(
                serde_json::from_slice(&plain).map_err(|e| StoreError::Corrupt(e.to_string()))?,
            );
        }
        Ok(out)
    }

    pub fn save_folder(&self, f: &Folder) -> Result<(), StoreError> {
        self.save(RecordKind::Folder, f.id.0, f)
    }
    pub fn save_host(&self, h: &Host) -> Result<(), StoreError> {
        self.save(RecordKind::Host, h.id.0, h)
    }
    pub fn save_credential(&self, c: &Credential) -> Result<(), StoreError> {
        self.save(RecordKind::Credential, c.id.0, c)
    }
    pub fn save_known_host(&self, k: &KnownHostEntry) -> Result<(), StoreError> {
        self.save(RecordKind::KnownHost, k.record_id(), k)
    }
    /// Workspace-level defaults; the record id is the workspace id.
    pub fn save_workspace_defaults(&self, d: &HostSettings) -> Result<(), StoreError> {
        self.save(RecordKind::WorkspaceDefaults, self.workspace.0, d)
    }

    pub fn folders(&self) -> Result<Vec<Folder>, StoreError> {
        self.load(RecordKind::Folder)
    }
    pub fn hosts(&self) -> Result<Vec<Host>, StoreError> {
        self.load(RecordKind::Host)
    }
    pub fn credentials(&self) -> Result<Vec<Credential>, StoreError> {
        self.load(RecordKind::Credential)
    }
    pub fn known_hosts(&self) -> Result<Vec<KnownHostEntry>, StoreError> {
        self.load(RecordKind::KnownHost)
    }
    pub fn workspace_defaults(&self) -> Result<Option<HostSettings>, StoreError> {
        Ok(self.load(RecordKind::WorkspaceDefaults)?.into_iter().next())
    }

    /// Soft delete: bumps the version and replaces the payload with an
    /// encrypted empty tombstone (so secrets do not linger). Unknown ids are a no-op.
    pub fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        let tx = self.store.tx()?;
        let version: Option<i64> = tx
            .query_row(
                "SELECT version FROM records WHERE id = ?1 AND workspace = ?2",
                params![id.as_bytes().as_slice(), self.ws_blob().as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(v) = version else { return Ok(()) };
        let version = v as u64 + 1;
        let ct = self.vault.encrypt_item(id, version, b"");
        tx.execute(
            "UPDATE records SET version = ?1, ciphertext = ?2, updated_at = ?3, deleted = 1
             WHERE id = ?4 AND workspace = ?5",
            params![
                version as i64,
                ct,
                now(),
                id.as_bytes().as_slice(),
                self.ws_blob().as_slice()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<WorkspaceSnapshot, StoreError> {
        Ok(WorkspaceSnapshot {
            folders: self.folders()?,
            hosts: self.hosts()?,
            credentials: self.credentials()?,
            known_hosts: self.known_hosts()?,
        })
    }
}
