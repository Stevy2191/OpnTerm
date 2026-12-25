// SPDX-License-Identifier: GPL-3.0-or-later
//! Server accounts on this device. An account holds any number of server
//! workspaces that share its vault; its sign-in (the refresh token) is kept
//! once per account, sealed with the account key.

use opnterm_vault::{UnlockedVault, VaultHeader};
use rusqlite::{OptionalExtension, params};
use zeroize::Zeroizing;

use crate::ids::{AccountId, WorkspaceId};
use crate::server_session::ServerSessionRecord;
use crate::store::{RecordKind, Store, StoreError, uuid_from_blob};

/// id, url, email, header JSON, sealed session.
type AccountSqlRow = (Vec<u8>, String, String, String, Option<Vec<u8>>);

/// The version the sealed session is bound to (AAD = account id + this).
const SESSION_VERSION: u64 = 1;

#[derive(Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub id: AccountId,
    /// The server's base URL.
    pub url: String,
    pub email: String,
    /// Cached so the account unlocks offline.
    pub vault_header: VaultHeader,
    /// The sign-in sealed with [`seal_session`]; `None` while signed out.
    pub session: Option<Vec<u8>>,
}

impl std::fmt::Debug for AccountRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountRow")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("email", &self.email)
            .field("session", &self.session.as_ref().map(|_| "<sealed>"))
            .finish_non_exhaustive()
    }
}

/// Seals a sign-in with the account key, bound to the account id.
pub fn seal_session(
    vault: &UnlockedVault,
    account: AccountId,
    s: &ServerSessionRecord,
) -> Result<Vec<u8>, StoreError> {
    let json =
        Zeroizing::new(serde_json::to_vec(s).map_err(|e| StoreError::Corrupt(e.to_string()))?);
    Ok(vault.encrypt_item(account.0, SESSION_VERSION, &json))
}

/// Opens a sign-in sealed by [`seal_session`] for the same account.
pub fn open_session(
    vault: &UnlockedVault,
    account: AccountId,
    sealed: &[u8],
) -> Result<ServerSessionRecord, StoreError> {
    let json = Zeroizing::new(vault.decrypt_item(account.0, SESSION_VERSION, sealed)?);
    serde_json::from_slice(&json).map_err(|e| StoreError::Corrupt(e.to_string()))
}

fn header_json(h: &VaultHeader) -> Result<String, StoreError> {
    serde_json::to_string(h).map_err(|e| StoreError::Corrupt(e.to_string()))
}

impl Store {
    /// Adds or replaces an account row.
    pub fn save_account(&self, a: &AccountRow) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO accounts(id, url, email, vault_header, session) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET url = excluded.url, email = excluded.email,
               vault_header = excluded.vault_header, session = excluded.session",
            params![
                a.id.0.as_bytes().as_slice(),
                a.url,
                a.email,
                header_json(&a.vault_header)?,
                a.session
            ],
        )?;
        Ok(())
    }

    pub fn accounts(&self) -> Result<Vec<AccountRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, email, vault_header, session FROM accounts ORDER BY email, url, id",
        )?;
        let rows: Vec<AccountSqlRow> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(id, url, email, header, session)| {
                Ok(AccountRow {
                    id: AccountId(uuid_from_blob(&id)?),
                    url,
                    email,
                    vault_header: serde_json::from_str(&header)
                        .map_err(|e| StoreError::Corrupt(e.to_string()))?,
                    session,
                })
            })
            .collect()
    }

    pub fn account(&self, id: AccountId) -> Result<Option<AccountRow>, StoreError> {
        Ok(self.accounts()?.into_iter().find(|a| a.id == id))
    }

    /// Replaces the sealed sign-in (`None`: signed out).
    pub fn set_account_session(
        &self,
        id: AccountId,
        sealed: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE accounts SET session = ?1 WHERE id = ?2",
            params![sealed, id.0.as_bytes().as_slice()],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!("unknown account {}", id.0)));
        }
        Ok(())
    }

    /// Replaces the account's cached vault header and that of each of its
    /// workspaces, in one transaction.
    pub fn set_account_header(&self, id: AccountId, h: &VaultHeader) -> Result<(), StoreError> {
        let json = header_json(h)?;
        let tx = self.tx()?;
        let changed = tx.execute(
            "UPDATE accounts SET vault_header = ?1 WHERE id = ?2",
            params![json, id.0.as_bytes().as_slice()],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!("unknown account {}", id.0)));
        }
        tx.execute(
            "UPDATE workspaces SET vault_header = ?1 WHERE account = ?2",
            params![json, id.0.as_bytes().as_slice()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets an account on this device (row and pull position). Its
    /// workspaces are the caller's to remove.
    pub fn delete_account(&self, id: AccountId) -> Result<(), StoreError> {
        let tx = self.tx()?;
        let b = id.0.as_bytes().as_slice();
        tx.execute("DELETE FROM accounts WHERE id = ?1", params![b])?;
        tx.execute("DELETE FROM sync_meta WHERE account = ?1", params![b])?;
        tx.execute(
            "DELETE FROM shared_workspaces WHERE account = ?1",
            params![b],
        )?;
        tx.execute(
            "UPDATE workspaces SET account = NULL WHERE account = ?1",
            params![b],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Gives an account its real id (a 3.1 workspace that was signed out
    /// when it was upgraded got a stand-in id until the next sign-in).
    pub fn rekey_account(&self, old: AccountId, new: AccountId) -> Result<(), StoreError> {
        if old == new {
            return Ok(());
        }
        let tx = self.tx()?;
        let (o, n) = (old.0.as_bytes().as_slice(), new.0.as_bytes().as_slice());
        let taken: bool = tx
            .query_row("SELECT 1 FROM accounts WHERE id = ?1", params![n], |_| {
                Ok(true)
            })
            .optional()?
            .unwrap_or(false);
        if taken {
            return Err(StoreError::Corrupt(
                "account already on this computer".into(),
            ));
        }
        tx.execute(
            "UPDATE accounts SET id = ?1, session = NULL WHERE id = ?2",
            params![n, o],
        )?;
        tx.execute(
            "UPDATE workspaces SET account = ?1 WHERE account = ?2",
            params![n, o],
        )?;
        tx.execute(
            "UPDATE sync_meta SET account = ?1 WHERE account = ?2",
            params![n, o],
        )?;
        tx.execute(
            "UPDATE shared_workspaces SET account = ?1 WHERE account = ?2",
            params![n, o],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every workspace's account (`None` for Local ones), in store order.
    pub fn workspace_accounts(&self) -> Result<Vec<(WorkspaceId, Option<AccountId>)>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT id, account FROM workspaces")?;
        let rows: Vec<(Vec<u8>, Option<Vec<u8>>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(w, a)| {
                Ok((
                    WorkspaceId(uuid_from_blob(&w)?),
                    a.map(|a| uuid_from_blob(&a).map(AccountId)).transpose()?,
                ))
            })
            .collect()
    }

    /// Removes a workspace from this device with all its records and sync
    /// state, in one transaction.
    pub fn remove_workspace(&self, ws: WorkspaceId) -> Result<(), StoreError> {
        let tx = self.tx()?;
        let b = ws.0.as_bytes().as_slice();
        tx.execute("DELETE FROM records WHERE workspace = ?1", params![b])?;
        tx.execute("DELETE FROM sync_state WHERE workspace = ?1", params![b])?;
        tx.execute("DELETE FROM host_metrics WHERE workspace = ?1", params![b])?;
        tx.execute("DELETE FROM activity WHERE workspace = ?1", params![b])?;
        tx.execute(
            "DELETE FROM metrics_history WHERE workspace = ?1",
            params![b],
        )?;
        tx.execute(
            "DELETE FROM host_detail_latest WHERE workspace = ?1",
            params![b],
        )?;
        tx.execute(
            "DELETE FROM shared_workspaces WHERE workspace = ?1",
            params![b],
        )?;
        tx.execute("DELETE FROM sync_meta WHERE account = ?1", params![b])?;
        tx.execute("DELETE FROM workspaces WHERE id = ?1", params![b])?;
        tx.commit()?;
        self.forget_compaction(ws);
        Ok(())
    }

    /// Removes one record and what was agreed about it, as if it had never
    /// been here (nothing is pushed).
    pub fn forget_record(&self, ws: WorkspaceId, id: uuid::Uuid) -> Result<(), StoreError> {
        let tx = self.tx()?;
        let p = params![id.as_bytes().as_slice(), ws.0.as_bytes().as_slice()];
        tx.execute("DELETE FROM records WHERE id = ?1 AND workspace = ?2", p)?;
        tx.execute(
            "DELETE FROM sync_state WHERE record_id = ?1 AND workspace = ?2",
            p,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the workspace holds any live record that would sync.
    pub fn workspace_has_records(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        let kinds: Vec<&str> = RecordKind::ALL
            .into_iter()
            .filter(|k| k.is_synced())
            .map(|k| k.as_str())
            .collect();
        let mut stmt = self
            .conn
            .prepare("SELECT kind FROM records WHERE workspace = ?1 AND deleted = 0")?;
        let found: Vec<String> = stmt
            .query_map(params![ws.0.as_bytes().as_slice()], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(found.iter().any(|k| kinds.contains(&k.as_str())))
    }

    /// Whether the workspace's synced name record is deleted (the
    /// workspace was deleted, here or on another device). Read from the
    /// plain row columns: no key needed.
    pub fn workspace_info_deleted(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT deleted FROM records WHERE workspace = ?1 AND kind = ?2",
                params![
                    ws.0.as_bytes().as_slice(),
                    RecordKind::WorkspaceInfo.as_str()
                ],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Ids of the workspace's live records of kinds that sync.
    pub fn live_synced_ids(&self, ws: WorkspaceId) -> Result<Vec<uuid::Uuid>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, kind FROM records WHERE workspace = ?1 AND deleted = 0")?;
        let rows: Vec<(Vec<u8>, String)> = stmt
            .query_map(params![ws.0.as_bytes().as_slice()], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .filter(|(_, k)| RecordKind::parse(k).is_some_and(RecordKind::is_synced))
            .map(|(id, _)| uuid_from_blob(&id))
            .collect()
    }

    /// Whether anything of the workspace was ever agreed with the server.
    pub fn workspace_ever_synced(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM sync_state WHERE workspace = ?1 LIMIT 1",
                params![ws.0.as_bytes().as_slice()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}
