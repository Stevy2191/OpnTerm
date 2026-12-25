// SPDX-License-Identifier: GPL-3.0-or-later
//! Sync state kept beside the records: what was last agreed with the server
//! (`sync_state`), how far this device has pulled (`sync_meta`), and the
//! device-local conflict notices. Dirtiness is derived from versions, never
//! flagged: a record is dirty when its version is newer than the synced one.

use crate::ids::WorkspaceId;
#[cfg(feature = "sqlite")]
use crate::repo::{WorkspaceRepo, now_ms};
use crate::store::RecordKind;
#[cfg(feature = "sqlite")]
use crate::store::{RECORD_FORMAT, Store, StoreError, uuid_from_blob};
#[cfg(feature = "sqlite")]
use crate::workspace_key::workspace_key_id;
#[cfg(feature = "sqlite")]
use opnterm_vault::UnlockedVault;
#[cfg(feature = "sqlite")]
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One record as sync sees it: decrypted JSON, not a typed model.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalRecord {
    pub workspace: WorkspaceId,
    pub id: Uuid,
    pub kind: RecordKind,
    pub version: u64,
    pub deleted: bool,
    /// Decrypted JSON; empty when `deleted`.
    pub payload: Vec<u8>,
    /// Milliseconds since the epoch.
    pub updated_at_ms: i64,
}

impl std::fmt::Debug for LocalRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalRecord")
            .field("workspace", &self.workspace)
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("version", &self.version)
            .field("deleted", &self.deleted)
            .field("payload", &format_args!("<{} bytes>", self.payload.len()))
            .field("updated_at_ms", &self.updated_at_ms)
            .finish()
    }
}

/// A record agreed with the server: `record` is written locally, and
/// `synced_version` with `base_ciphertext` (the sealed envelope the server
/// holds at that version) become its merge base. A record whose version is
/// above `synced_version` (a merge result) stays dirty and is pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub record: LocalRecord,
    pub synced_version: u64,
    pub base_ciphertext: Vec<u8>,
    /// Write the record only if the local copy is still at this version
    /// (a push answer: the user may have edited it meanwhile, and that
    /// newer edit must stay). The base is stored either way.
    pub only_if_version: Option<u64>,
}

impl Applied {
    /// The server agreed to exactly this record.
    pub fn agreed(record: LocalRecord, base_ciphertext: Vec<u8>) -> Applied {
        Applied {
            synced_version: record.version,
            record,
            base_ciphertext,
            only_if_version: None,
        }
    }
}

/// The most kinds remembered as skipped, and the longest kind name kept.
const MAX_SKIPPED_KINDS: usize = 32;
const MAX_KIND_LEN: usize = 64;

/// Items a pull left out because this version does not know their kind (a
/// newer app wrote them): they stay on the server, unapplied. A later
/// version that knows one of the kinds pulls again from `from_revision`,
/// so the items reach it although the pull went past them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedKinds {
    /// The lowest server revision of a skipped item.
    pub from_revision: u64,
    /// The kinds skipped (`RecordKind::as_str` of a newer app), sorted.
    pub kinds: Vec<String>,
}

impl SkippedKinds {
    /// Notes an item of `kind` at `revision` was skipped.
    pub fn add(&mut self, revision: u64, kind: &str) {
        self.from_revision = if self.kinds.is_empty() {
            revision
        } else {
            self.from_revision.min(revision)
        };
        let kind: String = kind.chars().take(MAX_KIND_LEN).collect();
        if !self.kinds.contains(&kind) && self.kinds.len() < MAX_SKIPPED_KINDS {
            self.kinds.push(kind);
            self.kinds.sort();
        }
    }

    /// Takes in what `other` skipped too.
    pub fn merge(&mut self, other: &SkippedKinds) {
        for k in &other.kinds {
            self.add(other.from_revision, k);
        }
    }

    /// This version knows one of the kinds now (it was updated): the
    /// skipped items should be pulled again.
    pub fn now_known(&self) -> bool {
        self.kinds.iter().any(|k| RecordKind::parse(k).is_some())
    }
}

/// Which rollback of the server this device has settled: a server put back
/// to older data (`opnterm_proto::RolledBack`) is only followed after the
/// person agreed, once per rollback.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackNote {
    /// The last one settled that the server told of.
    #[serde(default)]
    pub id: Option<String>,
    /// When this device last took the server's data as it was (Unix
    /// seconds): a rollback from before that is settled too.
    #[serde(default)]
    pub settled_at: Option<i64>,
    /// The highest revision the server ever answered an upload with: a
    /// device that only uploaded has not pulled up to it yet.
    #[serde(default)]
    pub seen: u64,
}

impl RollbackNote {
    /// Whether the rollback `id`, made at `at`, is one to ask about.
    pub fn is_new(&self, id: &str, at: i64) -> bool {
        self.id.as_deref() != Some(id) && self.settled_at.is_none_or(|t| at > t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictReason {
    /// Both devices changed the same field; this copy lost.
    BothEdited,
    /// This device edited a record another device deleted; the edit was kept
    /// and this notice records it.
    DeletedElsewhere,
    /// The person may no longer change this shared workspace: their edit was
    /// undone.
    ReadOnly,
}

/// The losing copy of a clash, kept on the device that lost it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConflictNotice {
    pub record_id: Uuid,
    pub kind: String,
    pub label: String,
    pub lost_payload: serde_json::Value,
    pub reason: ConflictReason,
    /// Milliseconds since the epoch.
    pub at: i64,
}

#[cfg(feature = "sqlite")]
type Row = (Vec<u8>, Vec<u8>, String, i64, i64, Vec<u8>, i64, bool);

#[cfg(feature = "sqlite")]
const SELECT_RECORD: &str =
    "SELECT r.workspace, r.id, r.kind, r.version, r.format, r.ciphertext, r.updated_at, r.deleted
     FROM records r";

#[cfg(feature = "sqlite")]
fn read_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

#[cfg(feature = "sqlite")]
fn decode(vault: &UnlockedVault, row: Row) -> Result<LocalRecord, StoreError> {
    let (ws, id, kind, version, format, ct, updated_at, deleted) = row;
    if format > RECORD_FORMAT as i64 {
        return Err(StoreError::NewerFormat {
            found: format.min(u16::MAX as i64) as u16,
            supported: RECORD_FORMAT,
        });
    }
    let id = uuid_from_blob(&id)?;
    let kind = RecordKind::parse(&kind)
        .ok_or_else(|| StoreError::Corrupt(format!("unknown record kind {kind}")))?;
    let plain = vault.decrypt_item(id, version as u64, &ct)?;
    Ok(LocalRecord {
        workspace: WorkspaceId(uuid_from_blob(&ws)?),
        id,
        kind,
        version: version as u64,
        deleted,
        payload: if deleted { Vec::new() } else { plain },
        updated_at_ms: updated_at,
    })
}

#[cfg(feature = "sqlite")]
fn synced_kinds_sql() -> String {
    RecordKind::ALL
        .into_iter()
        .filter(|k| k.is_synced())
        .map(|k| format!("'{}'", k.as_str()))
        .collect::<Vec<_>>()
        .join(",")
}

/// The records of a batch and their sync state.
#[cfg(feature = "sqlite")]
fn write_batch(
    tx: &rusqlite::Connection,
    vault: &UnlockedVault,
    batch: &[Applied],
) -> Result<(), StoreError> {
    for a in batch {
        let r = &a.record;
        if !r.kind.is_synced() {
            return Err(StoreError::Corrupt(format!(
                "record kind {} does not sync",
                r.kind.as_str()
            )));
        }
        if a.synced_version > r.version {
            return Err(StoreError::Corrupt(
                "synced version above the record's".into(),
            ));
        }
        let ws = r.workspace.0.as_bytes().as_slice();
        let current: Option<(i64, Vec<u8>)> = tx
            .query_row(
                "SELECT version, workspace FROM records WHERE id = ?1",
                params![r.id.as_bytes().as_slice()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((_, w)) = &current
            && w.as_slice() != ws
        {
            return Err(StoreError::Corrupt(format!(
                "record id {} belongs to another workspace",
                r.id
            )));
        }
        let write = match (a.only_if_version, &current) {
            (Some(v), Some((cur, _))) => *cur as u64 == v,
            _ => true,
        };
        let plain: &[u8] = if r.deleted { b"" } else { &r.payload };
        let ct = vault.encrypt_item(r.id, r.version, plain);
        let changed = if !write {
            1
        } else {
            tx.execute(
            "INSERT INTO records(id, workspace, kind, version, format, ciphertext, updated_at, deleted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, version = excluded.version,
               format = excluded.format, ciphertext = excluded.ciphertext,
               updated_at = excluded.updated_at, deleted = excluded.deleted
             WHERE records.workspace = excluded.workspace",
            params![
                r.id.as_bytes().as_slice(),
                ws,
                r.kind.as_str(),
                r.version as i64,
                RECORD_FORMAT,
                ct,
                r.updated_at_ms,
                r.deleted
            ],
            )?
        };
        if changed == 0 {
            return Err(StoreError::Corrupt(format!(
                "record id {} belongs to another workspace",
                r.id
            )));
        }
        tx.execute(
            "INSERT INTO sync_state(workspace, record_id, synced_version, base)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(workspace, record_id) DO UPDATE SET
               synced_version = excluded.synced_version, base = excluded.base",
            params![
                ws,
                r.id.as_bytes().as_slice(),
                a.synced_version as i64,
                a.base_ciphertext
            ],
        )?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
fn write_revision(tx: &rusqlite::Connection, account: Uuid, rev: u64) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO sync_meta(account, server_revision, last_sync) VALUES (?1, ?2, ?3)
         ON CONFLICT(account) DO UPDATE SET
           server_revision = excluded.server_revision, last_sync = excluded.last_sync",
        params![account.as_bytes().as_slice(), rev as i64, now_ms()],
    )?;
    Ok(())
}

#[cfg(feature = "sqlite")]
fn write_rollback_note(
    tx: &rusqlite::Connection,
    account: Uuid,
    note: &RollbackNote,
) -> Result<(), StoreError> {
    let text = serde_json::to_string(note).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    tx.execute(
        "INSERT INTO sync_meta(account, server_revision, rollback) VALUES (?1, 0, ?2)
         ON CONFLICT(account) DO UPDATE SET rollback = excluded.rollback",
        params![account.as_bytes().as_slice(), text],
    )?;
    Ok(())
}

#[cfg(feature = "sqlite")]
impl Store {
    /// Records of `workspaces` that must be pushed: synced kinds that are new
    /// (never agreed with the server) or changed since. A record created and
    /// deleted before it ever synced is not dirty: the server never knew it.
    pub fn dirty_records(
        &self,
        vault: &UnlockedVault,
        workspaces: &[WorkspaceId],
    ) -> Result<Vec<LocalRecord>, StoreError> {
        let sql = format!(
            "{SELECT_RECORD} LEFT JOIN sync_state s
               ON s.workspace = r.workspace AND s.record_id = r.id
             WHERE r.workspace = ?1 AND r.kind IN ({})
               AND ((s.record_id IS NULL AND r.deleted = 0) OR r.version > s.synced_version)
             ORDER BY r.id",
            synced_kinds_sql()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut out = Vec::new();
        for ws in workspaces {
            let rows: Vec<Row> = stmt
                .query_map(params![ws.0.as_bytes().as_slice()], read_row)?
                .collect::<Result<_, _>>()?;
            for row in rows {
                out.push(decode(vault, row)?);
            }
        }
        Ok(out)
    }

    /// One record of `workspace`, deleted or not, any kind.
    pub fn sync_record(
        &self,
        vault: &UnlockedVault,
        workspace: WorkspaceId,
        id: Uuid,
    ) -> Result<Option<LocalRecord>, StoreError> {
        let row = self
            .conn
            .query_row(
                &format!("{SELECT_RECORD} WHERE r.id = ?1 AND r.workspace = ?2"),
                params![id.as_bytes().as_slice(), workspace.0.as_bytes().as_slice()],
                read_row,
            )
            .optional()?;
        row.map(|r| decode(vault, r)).transpose()
    }

    /// Finds a record by id alone (server items are per account, so the
    /// workspace is only known once the item is opened).
    pub fn sync_record_any(
        &self,
        vault: &UnlockedVault,
        id: Uuid,
    ) -> Result<Option<LocalRecord>, StoreError> {
        let row = self
            .conn
            .query_row(
                &format!("{SELECT_RECORD} WHERE r.id = ?1"),
                params![id.as_bytes().as_slice()],
                read_row,
            )
            .optional()?;
        row.map(|r| decode(vault, r)).transpose()
    }

    /// The version last agreed with the server and its sealed envelope.
    pub fn sync_base(
        &self,
        workspace: WorkspaceId,
        id: Uuid,
    ) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT synced_version, base FROM sync_state WHERE workspace = ?1 AND record_id = ?2",
                params![workspace.0.as_bytes().as_slice(), id.as_bytes().as_slice()],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
            )
            .optional()?)
    }

    /// Writes a batch agreed with the server in ONE transaction: each record
    /// re-encrypted at its version (or as a tombstone), its sync state, and
    /// optionally the account's server revision. Any failure applies nothing.
    pub fn apply_synced(
        &self,
        vault: &UnlockedVault,
        batch: &[Applied],
        server_revision: Option<(Uuid, u64)>,
    ) -> Result<(), StoreError> {
        let tx = self.tx()?;
        write_batch(&tx, vault, batch)?;
        if let Some((account, rev)) = server_revision {
            write_revision(&tx, account, rev)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Takes the server's data as it is, in ONE transaction: every synced
    /// record of the account's `workspaces` is forgotten (changes not
    /// uploaded too), `batch` is written, and `note` says this rollback is
    /// settled. Returns the workspaces the server knows nothing of.
    ///
    /// For a shared workspace's own stream `account` is its id: its key
    /// stays then, which is an item of the account.
    pub fn follow_server(
        &self,
        vault: &UnlockedVault,
        account: Uuid,
        workspaces: &[WorkspaceId],
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError> {
        let tx = self.tx()?;
        for ws in workspaces {
            let b = ws.0.as_bytes().as_slice();
            let kept = (ws.0 == account).then(|| workspace_key_id(*ws));
            let kept = kept.as_ref().map(|k| k.as_bytes().as_slice());
            tx.execute(
                &format!(
                    "DELETE FROM records WHERE workspace = ?1 AND id IS NOT ?2 AND kind IN ({})",
                    synced_kinds_sql()
                ),
                params![b, kept],
            )?;
            tx.execute(
                "DELETE FROM sync_state WHERE workspace = ?1 AND record_id IS NOT ?2",
                params![b, kept],
            )?;
        }
        write_batch(&tx, vault, batch)?;
        write_revision(&tx, account, server_revision)?;
        write_rollback_note(&tx, account, note)?;
        tx.commit()?;
        Ok(workspaces
            .iter()
            .filter(|ws| !batch.iter().any(|a| a.record.workspace == **ws))
            .copied()
            .collect())
    }

    /// Which rollback of the server this device has settled.
    pub fn rollback_note(&self, account: Uuid) -> Result<RollbackNote, StoreError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT rollback FROM sync_meta WHERE account = ?1",
                params![account.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(text
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default())
    }

    pub fn set_rollback_note(&self, account: Uuid, note: &RollbackNote) -> Result<(), StoreError> {
        write_rollback_note(&self.conn, account, note)
    }

    /// How far this device has pulled the account (0 = never).
    pub fn server_revision(&self, account: Uuid) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT server_revision FROM sync_meta WHERE account = ?1",
                params![account.as_bytes().as_slice()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map_or(0, |v| v as u64))
    }

    /// What pulls of the account left out (see [`SkippedKinds`]); `None`
    /// when nothing was, or the note cannot be read.
    pub fn sync_skipped(&self, account: Uuid) -> Result<Option<SkippedKinds>, StoreError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT skipped FROM sync_meta WHERE account = ?1",
                params![account.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(text
            .and_then(|t| serde_json::from_str::<SkippedKinds>(&t).ok())
            .filter(|s| !s.kinds.is_empty()))
    }

    /// Replaces the note of what pulls of the account left out.
    pub fn set_sync_skipped(
        &self,
        account: Uuid,
        skipped: Option<&SkippedKinds>,
    ) -> Result<(), StoreError> {
        let text = skipped
            .filter(|s| !s.kinds.is_empty())
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| StoreError::Corrupt(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO sync_meta(account, server_revision, skipped) VALUES (?1, 0, ?2)
             ON CONFLICT(account) DO UPDATE SET skipped = excluded.skipped",
            params![account.as_bytes().as_slice(), text],
        )?;
        Ok(())
    }

    /// When the account last finished a sync step (ms since the epoch).
    pub fn last_sync(&self, account: Uuid) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT last_sync FROM sync_meta WHERE account = ?1",
                params![account.as_bytes().as_slice()],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Notes that a round finished without anything to apply.
    pub fn touch_last_sync(&self, account: Uuid) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sync_meta(account, server_revision, last_sync) VALUES (?1, 0, ?2)
             ON CONFLICT(account) DO UPDATE SET last_sync = excluded.last_sync",
            params![account.as_bytes().as_slice(), now_ms()],
        )?;
        Ok(())
    }

    /// Number of records of `workspaces` the server has agreed (Settings).
    pub fn synced_count(&self, workspaces: &[WorkspaceId]) -> Result<u64, StoreError> {
        let mut n = 0u64;
        for ws in workspaces {
            n += self.conn.query_row(
                "SELECT COUNT(*) FROM sync_state s JOIN records r
                   ON r.id = s.record_id AND r.workspace = s.workspace
                 WHERE s.workspace = ?1 AND r.deleted = 0",
                params![ws.0.as_bytes().as_slice()],
                |r| r.get::<_, i64>(0),
            )? as u64;
        }
        Ok(n)
    }
}

#[cfg(feature = "sqlite")]
impl WorkspaceRepo<'_> {
    fn account(&self) -> Result<Uuid, StoreError> {
        self.store
            .workspace_account(self.workspace)?
            .ok_or_else(|| StoreError::Corrupt("not a server workspace".into()))
    }

    pub fn dirty_records(&self) -> Result<Vec<LocalRecord>, StoreError> {
        self.store.dirty_records(self.vault, &[self.workspace])
    }

    pub fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError> {
        self.store.sync_record(self.vault, self.workspace, id)
    }

    pub fn sync_base(&self, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        self.store.sync_base(self.workspace, id)
    }

    /// See [`Store::apply_synced`]; every record must belong to this
    /// workspace, and the revision is stored for this workspace's account.
    pub fn apply_synced(
        &self,
        batch: &[Applied],
        server_revision: Option<u64>,
    ) -> Result<(), StoreError> {
        if batch.iter().any(|a| a.record.workspace != self.workspace) {
            return Err(StoreError::Corrupt("workspace mismatch".into()));
        }
        let rev = match server_revision {
            Some(r) => Some((self.account()?, r)),
            None => None,
        };
        self.store.apply_synced(self.vault, batch, rev)
    }

    pub fn server_revision(&self) -> Result<u64, StoreError> {
        self.store.server_revision(self.account()?)
    }

    /// Keeps a losing copy on this device (never synced).
    pub fn save_conflict(&self, notice: &ConflictNotice) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        self.save(RecordKind::SyncConflict, id, notice)?;
        Ok(id)
    }

    /// Conflict notices, newest first.
    pub fn conflicts(&self) -> Result<Vec<(Uuid, ConflictNotice)>, StoreError> {
        let mut v: Vec<(Uuid, ConflictNotice)> = self.load_with_ids(RecordKind::SyncConflict)?;
        v.sort_by(|a, b| b.1.at.cmp(&a.1.at).then(a.0.cmp(&b.0)));
        Ok(v)
    }

    /// Puts a conflict notice's losing copy back as a new local version
    /// (it then syncs). A lost deletion deletes the record again.
    pub fn restore_conflict(&self, notice_id: Uuid) -> Result<(), StoreError> {
        let notice = self
            .conflicts()?
            .into_iter()
            .find(|(id, _)| *id == notice_id)
            .map(|(_, n)| n)
            .ok_or_else(|| StoreError::Corrupt("no such conflict notice".into()))?;
        let kind = RecordKind::parse(&notice.kind)
            .filter(|k| k.is_synced())
            .ok_or_else(|| StoreError::Corrupt("a notice of a kind that does not sync".into()))?;
        if notice.lost_payload.is_null() {
            self.delete(notice.record_id)?;
        } else {
            self.save(kind, notice.record_id, &notice.lost_payload)?;
        }
        self.dismiss_conflict(notice_id)
    }

    /// Removes a notice for good (it is device-local, so no tombstone).
    pub fn dismiss_conflict(&self, id: Uuid) -> Result<(), StoreError> {
        self.store.conn.execute(
            "DELETE FROM records WHERE id = ?1 AND workspace = ?2 AND kind = ?3",
            params![
                id.as_bytes().as_slice(),
                self.workspace.0.as_bytes().as_slice(),
                RecordKind::SyncConflict.as_str()
            ],
        )?;
        Ok(())
    }
}
