// SPDX-License-Identifier: GPL-3.0-or-later
//! What a device keeps about shared workspaces (#131) beside their records:
//! whose they are here, the person's role, and who is in them.

use std::collections::BTreeMap;

use opnterm_proto::sharing::Role;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Credential, CredentialChoice, CredentialKind, Workspace};
use crate::repo::WorkspaceSnapshot;

#[cfg(feature = "sqlite")]
use crate::ids::{AccountId, WorkspaceId};
#[cfg(feature = "sqlite")]
use crate::store::{Store, StoreError, uuid_from_blob};
#[cfg(feature = "sqlite")]
use rusqlite::{OptionalExtension, params};

/// A shared workspace as this device last heard of it, so roles hold
/// offline too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMark {
    pub role: Role,
    #[serde(default)]
    pub members: u32,
    /// User names of the members seen so far, also of those who left: they
    /// say who last changed something.
    #[serde(default)]
    pub people: BTreeMap<Uuid, String>,
}

impl SharedMark {
    pub fn new(role: Role, members: u32) -> SharedMark {
        SharedMark {
            role,
            members,
            people: BTreeMap::new(),
        }
    }
}

/// The logins with a password or key that a member of workspace `w` sees, by
/// name: the credentials, and those kept in hosts, folders and the
/// workspace's defaults.
pub fn saved_logins(w: &Workspace, s: &WorkspaceSnapshot) -> Vec<String> {
    let secret = |c: &Credential| {
        matches!(
            c.kind,
            CredentialKind::VaultPassword { .. } | CredentialKind::VaultKey { .. }
        ) && !c.kind.secret_missing()
    };
    let own = |c: &CredentialChoice| matches!(c, CredentialChoice::Own(c) if secret(c));
    let hosts = s.hosts.iter().filter(|h| own(&h.settings.credential));
    let folders = s.folders.iter().filter(|f| own(&f.defaults.credential));
    (s.credentials.iter().filter(|c| secret(c)))
        .map(|c| c.name.clone())
        .chain(hosts.map(|h| h.name.clone()))
        .chain(folders.map(|f| f.name.clone()))
        .chain(
            (own(&w.defaults.credential) || w.defaults.kinds.values().any(|k| own(&k.credential)))
                .then(|| w.name.clone()),
        )
        .collect()
}

#[cfg(feature = "sqlite")]
impl Store {
    /// The shared workspaces on this device and the account each is synced
    /// with. One whose first pull is still to come has no workspace row yet.
    pub fn shared_marks(&self) -> Result<Vec<(WorkspaceId, AccountId, SharedMark)>, StoreError> {
        let mut st = self
            .conn
            .prepare("SELECT workspace, account, mark FROM shared_workspaces ORDER BY rowid")?;
        let rows: Vec<(Vec<u8>, Vec<u8>, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(ws, account, mark)| {
                Ok((
                    WorkspaceId(uuid_from_blob(&ws)?),
                    AccountId(uuid_from_blob(&account)?),
                    serde_json::from_str(&mark).map_err(|e| StoreError::Corrupt(e.to_string()))?,
                ))
            })
            .collect()
    }

    pub fn set_shared_mark(
        &self,
        ws: WorkspaceId,
        account: AccountId,
        mark: &SharedMark,
    ) -> Result<(), StoreError> {
        let text = serde_json::to_string(mark).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO shared_workspaces(workspace, account, mark) VALUES (?1, ?2, ?3)
             ON CONFLICT(workspace) DO UPDATE SET account = excluded.account, mark = excluded.mark",
            params![
                ws.0.as_bytes().as_slice(),
                account.0.as_bytes().as_slice(),
                text
            ],
        )?;
        Ok(())
    }

    /// The workspace is the account's own again (a server put back to before
    /// it was shared). Its records stay.
    pub fn drop_shared_mark(&self, ws: WorkspaceId) -> Result<(), StoreError> {
        let tx = self.tx()?;
        let b = ws.0.as_bytes().as_slice();
        tx.execute(
            "DELETE FROM shared_workspaces WHERE workspace = ?1",
            params![b],
        )?;
        tx.execute("DELETE FROM sync_meta WHERE account = ?1", params![b])?;
        tx.commit()?;
        Ok(())
    }

    /// Notes who last changed each of these records of `ws`.
    pub fn note_changed_by(
        &self,
        ws: WorkspaceId,
        by: &BTreeMap<Uuid, Uuid>,
    ) -> Result<(), StoreError> {
        let tx = self.tx()?;
        for (id, user) in by {
            tx.execute(
                "UPDATE sync_state SET changed_by = ?3 WHERE workspace = ?1 AND record_id = ?2",
                params![
                    ws.0.as_bytes().as_slice(),
                    id.as_bytes().as_slice(),
                    user.as_bytes().as_slice()
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Who last changed a record of a shared workspace, as the server says.
    pub fn changed_by(&self, ws: WorkspaceId, id: Uuid) -> Result<Option<Uuid>, StoreError> {
        let by: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT changed_by FROM sync_state WHERE workspace = ?1 AND record_id = ?2",
                params![ws.0.as_bytes().as_slice(), id.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        by.map(|b| uuid_from_blob(&b)).transpose()
    }
}
