// SPDX-License-Identifier: GPL-3.0-or-later
//! Workspace-scoped repository: JSON payloads encrypted per record.
use crate::ids::WorkspaceId;
use crate::model::{Credential, Folder, Host, Snippet};
#[cfg(feature = "sqlite")]
use crate::model::{CredentialChoice, HostSettings, Protocol};
#[cfg(feature = "sqlite")]
use crate::store::{RECORD_FORMAT, RecordKind, Store, StoreError, uuid_from_blob};
#[cfg(feature = "sqlite")]
use opnterm_vault::UnlockedVault;
#[cfg(feature = "sqlite")]
use rusqlite::{OptionalExtension, params};
#[cfg(feature = "sqlite")]
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
#[cfg(feature = "sqlite")]
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

impl KnownHostEntry {
    #[cfg(feature = "sqlite")]
    fn matches(&self, other: &KnownHostEntry) -> bool {
        self.host.to_lowercase() == other.host.to_lowercase()
            && self.port == other.port
            && self.algorithm == other.algorithm
    }
}

/// A server workspace's synced name. Its record id is derived from the
/// workspace id ([`workspace_info_id`]), so every device writes the same
/// record; deleting it deletes the workspace on every device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub name: String,
}

/// The record id of a workspace's [`WorkspaceInfo`].
pub fn workspace_info_id(ws: WorkspaceId) -> Uuid {
    Uuid::new_v5(&ws.0, b"opnterm workspace info")
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorkspaceSnapshot {
    pub folders: Vec<Folder>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub known_hosts: Vec<KnownHostEntry>,
    pub snippets: Vec<Snippet>,
    /// WireGuard networks (never their device-local keys).
    pub networks: Vec<crate::network::Network>,
    /// The script library (#18).
    pub scripts: Vec<crate::scripts::Script>,
    /// Backup destinations (#21): SFTP and SMB (folders are kept on the
    /// device).
    pub destinations: Vec<crate::destinations::Destination>,
}

/// The key for a new folder (`folder`) or host placed after the last one of
/// its kind in `parent`.
pub fn next_order_key(
    snap: &WorkspaceSnapshot,
    parent: Option<crate::ids::FolderId>,
    folder: bool,
) -> crate::order::OrderKey {
    let last = if folder {
        snap.folders
            .iter()
            .filter(|f| f.parent == parent)
            .map(|f| &f.order_key)
            .max()
    } else {
        snap.hosts
            .iter()
            .filter(|h| h.folder == parent)
            .map(|h| &h.order_key)
            .max()
    };
    crate::order::OrderKey::between(last, None)
}

#[cfg(feature = "sqlite")]
pub struct WorkspaceRepo<'a> {
    pub store: &'a Store,
    pub vault: &'a UnlockedVault,
    pub workspace: WorkspaceId,
}

/// Milliseconds since the epoch (record `updated_at`; sync compares them).
#[cfg(feature = "sqlite")]
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(feature = "sqlite")]
impl WorkspaceRepo<'_> {
    fn ws_blob(&self) -> [u8; 16] {
        *self.workspace.0.as_bytes()
    }

    pub(crate) fn save<T: Serialize>(
        &self,
        kind: RecordKind,
        id: Uuid,
        value: &T,
    ) -> Result<(), StoreError> {
        let mut new =
            serde_json::to_value(value).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        let tx = self.store.tx()?;
        let existing: Option<(i64, String, i64, Vec<u8>, bool)> = tx
            .query_row(
                "SELECT version, kind, format, ciphertext, deleted FROM records
                 WHERE id = ?1 AND workspace = ?2",
                params![id.as_bytes().as_slice(), self.ws_blob().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((_, k, ..)) = &existing
            && k != kind.as_str()
        {
            return Err(StoreError::Corrupt(format!("record {id} has kind {k}")));
        }
        // Keep fields a newer app wrote that this one does not know.
        if let Some((v, _, format, ct, false)) = &existing
            && *format <= RECORD_FORMAT as i64
        {
            let plain = zeroize::Zeroizing::new(self.vault.decrypt_item(id, *v as u64, ct)?);
            if let Ok(old) = serde_json::from_slice::<serde_json::Value>(&plain) {
                new = crate::json::overlay(&old, new);
            }
        }
        let json = zeroize::Zeroizing::new(
            serde_json::to_vec(&new).map_err(|e| StoreError::Corrupt(e.to_string()))?,
        );
        let version = existing.map_or(1, |(v, ..)| v as u64 + 1);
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
                now_ms()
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
        Ok(self
            .load_with_ids(kind)?
            .into_iter()
            .map(|(_, v)| v)
            .collect())
    }

    pub(crate) fn load_with_ids<T: DeserializeOwned>(
        &self,
        kind: RecordKind,
    ) -> Result<Vec<(Uuid, T)>, StoreError> {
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
            out.push((
                id,
                serde_json::from_slice(&plain).map_err(|e| StoreError::Corrupt(e.to_string()))?,
            ));
        }
        Ok(out)
    }

    fn check_ws(&self, ws: WorkspaceId) -> Result<(), StoreError> {
        if ws == self.workspace {
            Ok(())
        } else {
            Err(StoreError::Corrupt("workspace mismatch".into()))
        }
    }

    fn check_settings(&self, s: &HostSettings) -> Result<(), StoreError> {
        match &s.credential {
            CredentialChoice::Own(c) => self.check_ws(c.workspace),
            _ => Ok(()),
        }
    }

    pub fn save_folder(&self, f: &Folder) -> Result<(), StoreError> {
        self.check_ws(f.workspace)?;
        self.check_settings(&f.defaults)?;
        self.save(RecordKind::Folder, f.id.0, f)
    }
    pub fn save_host(&self, h: &Host) -> Result<(), StoreError> {
        self.check_ws(h.workspace)?;
        if h.protocol == Protocol::Unknown {
            return Err(StoreError::NewerHost);
        }
        self.check_settings(&h.settings)?;
        self.save(RecordKind::Host, h.id.0, h)
    }
    pub fn save_credential(&self, c: &Credential) -> Result<(), StoreError> {
        self.check_ws(c.workspace)?;
        self.save(RecordKind::Credential, c.id.0, c)
    }
    /// Known-host records get random ids (no address-derived ids at rest);
    /// an existing record for the same host/port/algorithm is updated in place.
    pub fn save_known_host(&self, k: &KnownHostEntry) -> Result<(), StoreError> {
        let id = self
            .load_with_ids::<KnownHostEntry>(RecordKind::KnownHost)?
            .into_iter()
            .find(|(_, e)| e.matches(k))
            .map_or_else(Uuid::new_v4, |(id, _)| id);
        self.save(RecordKind::KnownHost, id, k)
    }
    /// "Forget key": removes every saved host key for `host`:`port` (any
    /// algorithm), so the next connection asks again. Returns how many.
    pub fn forget_known_host(&self, host: &str, port: u16) -> Result<usize, StoreError> {
        let mut n = 0;
        for (id, e) in self.load_with_ids::<KnownHostEntry>(RecordKind::KnownHost)? {
            if e.port == port && e.host.eq_ignore_ascii_case(host) {
                self.delete(id)?;
                n += 1;
            }
        }
        Ok(n)
    }
    pub fn save_snippet(&self, s: &Snippet) -> Result<(), StoreError> {
        self.check_ws(s.workspace)?;
        self.save(RecordKind::Snippet, s.id.0, s)
    }
    pub fn save_script(&self, s: &crate::scripts::Script) -> Result<(), StoreError> {
        self.check_ws(s.workspace)?;
        self.save(RecordKind::Script, s.id.0, s)
    }
    pub fn save_destination(&self, d: &crate::destinations::Destination) -> Result<(), StoreError> {
        self.check_ws(d.workspace)?;
        self.save(RecordKind::Destination, d.id.0, d)
    }
    /// The backup destinations, by name.
    pub fn destinations(&self) -> Result<Vec<crate::destinations::Destination>, StoreError> {
        let mut v: Vec<crate::destinations::Destination> = self.load(RecordKind::Destination)?;
        v.sort_by(|a, b| crate::order::natural_cmp(&a.name, &b.name));
        Ok(v)
    }
    /// The script library, by name.
    pub fn scripts(&self) -> Result<Vec<crate::scripts::Script>, StoreError> {
        let mut v: Vec<crate::scripts::Script> = self.load(RecordKind::Script)?;
        v.sort_by(|a, b| crate::order::natural_cmp(&a.name, &b.name));
        Ok(v)
    }
    /// Workspace-level defaults; the record id is the workspace id.
    pub fn save_workspace_defaults(&self, d: &HostSettings) -> Result<(), StoreError> {
        self.save(RecordKind::WorkspaceDefaults, self.workspace.0, d)
    }

    /// The workspace's synced name (server workspaces).
    pub fn save_workspace_info(&self, info: &WorkspaceInfo) -> Result<(), StoreError> {
        self.save(
            RecordKind::WorkspaceInfo,
            workspace_info_id(self.workspace),
            info,
        )
    }

    pub fn workspace_info(&self) -> Result<Option<WorkspaceInfo>, StoreError> {
        Ok(self.load(RecordKind::WorkspaceInfo)?.into_iter().next())
    }

    /// The workspace's own key (server workspaces that moved, #131).
    pub fn save_workspace_key(
        &self,
        key: &crate::workspace_key::WorkspaceKeyRecord,
    ) -> Result<(), StoreError> {
        self.save(
            RecordKind::WorkspaceKey,
            crate::workspace_key::workspace_key_id(self.workspace),
            key,
        )
    }

    pub fn workspace_key(
        &self,
    ) -> Result<Option<crate::workspace_key::WorkspaceKeyRecord>, StoreError> {
        Ok(self.load(RecordKind::WorkspaceKey)?.into_iter().next())
    }

    /// The account's look (#112), kept in its Personal workspace.
    pub fn save_look(&self, look: &crate::look::Look) -> Result<(), StoreError> {
        self.save(RecordKind::Look, crate::look::look_id(self.workspace), look)
    }

    pub fn look(&self) -> Result<Option<crate::look::Look>, StoreError> {
        Ok(self.load(RecordKind::Look)?.into_iter().next())
    }

    /// An imported skin's text files, synced to the account's devices;
    /// `false` (and nothing saved) when they are too large to sync.
    pub fn save_synced_skin(&self, skin: &crate::look::SyncedSkin) -> Result<bool, StoreError> {
        if !skin.fits() {
            return Ok(false);
        }
        self.save(
            RecordKind::Skin,
            crate::look::skin_id(self.workspace, &skin.id),
            skin,
        )?;
        Ok(true)
    }

    pub fn synced_skins(&self) -> Result<Vec<crate::look::SyncedSkin>, StoreError> {
        self.load(RecordKind::Skin)
    }

    /// Stops syncing an imported skin (it was deleted).
    pub fn delete_synced_skin(&self, id: &str) -> Result<(), StoreError> {
        self.delete(crate::look::skin_id(self.workspace, id))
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
    pub fn snippets(&self) -> Result<Vec<Snippet>, StoreError> {
        let mut v: Vec<Snippet> = self.load(RecordKind::Snippet)?;
        v.sort_by(|a, b| a.order_key.cmp(&b.order_key));
        Ok(v)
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
                now_ms(),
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
            snippets: self.snippets()?,
            scripts: self.scripts()?,
            destinations: self.destinations()?,
            networks: self.networks()?,
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ids::HostId;
    use crate::model::{Workspace, WorkspaceKind};
    use crate::order::OrderKey;
    use opnterm_vault::{KdfParams, create_vault};

    const KDF: KdfParams = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    fn raw_record(repo: &WorkspaceRepo, id: HostId) -> serde_json::Value {
        repo.load_with_ids::<serde_json::Value>(RecordKind::Host)
            .unwrap()
            .into_iter()
            .find(|(i, _)| *i == id.0)
            .unwrap()
            .1
    }

    #[test]
    fn a_host_type_from_a_newer_app_leaves_the_others_readable() {
        let store = Store::open_in_memory().unwrap();
        let (vault, header, _) = create_vault("correct horse battery", KDF).unwrap();
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: "A".into(),
            kind: WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        store.create_workspace(&ws, &header).unwrap();
        let repo = WorkspaceRepo {
            store: &store,
            vault: &vault,
            workspace: ws.id,
        };
        let host = |name: &str| Host {
            id: HostId::new(),
            workspace: ws.id,
            folder: None,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: "10.0.0.1".into(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        };
        for name in ["a", "c"] {
            repo.save_host(&host(name)).unwrap();
        }
        let newer = host("b");
        let mut record = serde_json::to_value(&newer).unwrap();
        record["protocol"] = "Teleport".into();
        repo.save(RecordKind::Host, newer.id.0, &record).unwrap();

        let hosts = repo.hosts().unwrap();
        assert_eq!(hosts.len(), 3);
        let unknown = hosts.iter().find(|h| h.id == newer.id).unwrap();
        assert_eq!(unknown.protocol, Protocol::Unknown);

        // And it is never written back.
        assert_eq!(repo.save_host(unknown), Err(StoreError::NewerHost));
        assert_eq!(raw_record(&repo, newer.id)["protocol"], "Teleport");
        repo.delete(newer.id.0).unwrap();
        assert_eq!(repo.hosts().unwrap().len(), 2);
    }
}
