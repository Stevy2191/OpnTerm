// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server's copies of the workspace keys. The database holds them sealed
//! to the sessions key, which is never in it; opened keys stay in memory.
//!
//! Changing the sessions key: with the old one in
//! `OPNTERM_SESSIONS_KEY_PREVIOUS`, [`rotate`] seals everything kept again
//! to the new key when the server starts. Without the old one, a workspace
//! stays closed to the server until an app hands its key over again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use opnterm_proto::ErrorCode;
use opnterm_proto::hub::{NOT_MOVED, SealedWorkspaceKey};
use opnterm_vault::WorkspaceKey;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use crate::api::State;
use crate::error::AppError;
use crate::sessions::SessionsKey;

/// By account and workspace: the key and its fingerprint.
type OpenKeys = HashMap<(String, Uuid), (String, Arc<WorkspaceKey>)>;

/// The workspace keys the server opened, in memory only.
#[derive(Default)]
pub struct HubKeys {
    open: Mutex<OpenKeys>,
}

impl HubKeys {
    /// The key of `uid`'s workspace `ws`. `NotMoved` when the server has
    /// none, or its copy is sealed to a sessions key it no longer has.
    // Its first caller comes with resolving hosts on the server.
    #[allow(dead_code)]
    pub async fn get(
        &self,
        state: &State,
        uid: &str,
        ws: Uuid,
    ) -> Result<Arc<WorkspaceKey>, AppError> {
        let closed = || AppError::Api(ErrorCode::NotMoved, NOT_MOVED);
        let id = uid.to_owned();
        let row = state.db.call(move |c| kept(c, &id, ws)).await?;
        let Some((fp, sealed, sealed_to)) = row else {
            return Err(closed());
        };
        if sealed_to != state.sessions_key.fingerprint {
            return Err(closed());
        }
        let slot = (uid.to_owned(), ws);
        if let Some((have, key)) = self.open.lock().expect("hub keys lock").get(&slot)
            && *have == fp
        {
            return Ok(key.clone());
        }
        let sealed: SealedWorkspaceKey =
            serde_json::from_str(&sealed).map_err(AppError::internal)?;
        let key = state
            .sessions_key
            .open_workspace_key(&sealed)
            .map_err(|_| closed())?;
        let key = Arc::new(key);
        self.open
            .lock()
            .expect("hub keys lock")
            .insert(slot, (fp, key.clone()));
        Ok(key)
    }

    /// Forgets the key of a deleted workspace.
    pub fn forget(&self, uid: &str, ws: Uuid) {
        self.open
            .lock()
            .expect("hub keys lock")
            .remove(&(uid.to_owned(), ws));
    }
}

/// `(key_fp, sealed, sealed_to)` of a workspace.
fn kept(c: &Connection, uid: &str, ws: Uuid) -> Result<Option<(String, String, String)>, AppError> {
    Ok(c.query_row(
        "SELECT key_fp, sealed, sealed_to FROM workspaces WHERE user_id = ?1 AND id = ?2",
        params![uid, &ws.as_bytes()[..]],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()?)
}

/// At start, with `OPNTERM_SESSIONS_KEY_PREVIOUS` set: seals what is kept
/// for the previous key again to the current one (workspace keys, kept
/// credentials, snippet bodies, run output and "Unlock with the account"
/// parts). Returns how many rows changed.
pub(crate) async fn rotate(state: &State) -> Result<usize, AppError> {
    let st = state.clone();
    state
        .db
        .call(move |c| {
            let Some(prev) = st.sessions_key_previous.as_ref() else {
                return Ok(0);
            };
            // Reads, seals again in memory and writes in one transaction.
            let tx = c.transaction()?;
            let changed = reseal(&tx, prev, &st.sessions_key)?;
            tx.commit()?;
            Ok(changed)
        })
        .await
}

fn reseal(tx: &Transaction<'_>, prev: &SessionsKey, key: &SessionsKey) -> Result<usize, AppError> {
    if key.fingerprint == prev.fingerprint {
        return Ok(0);
    }
    let mut changed = reseal_workspaces(tx, prev, key)?;
    changed += crate::sessions::stored::reseal_bundles(tx, prev, key)?;
    for (table, column, context) in [
        ("scheduled_snippets", "body", "snippet"),
        ("snippet_runs", "output", "run"),
        (
            "account_unlocks",
            "part",
            crate::api::passkey::ACCOUNT_UNLOCK_CONTEXT,
        ),
    ] {
        changed += reseal_column(tx, table, column, context, (prev, key))?;
    }
    Ok(changed)
}

fn reseal_workspaces(
    tx: &Transaction<'_>,
    prev: &SessionsKey,
    key: &SessionsKey,
) -> Result<usize, AppError> {
    let mut q = tx.prepare("SELECT user_id, id, sealed FROM workspaces WHERE sealed_to = ?1")?;
    let rows: Vec<(String, Vec<u8>, String)> = q
        .query_map([&prev.fingerprint], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (uid, id, json) in rows {
        let Ok(old) = serde_json::from_str::<SealedWorkspaceKey>(&json) else {
            continue;
        };
        let Ok(k) = prev.open_workspace_key(&old) else {
            continue;
        };
        let Ok(new) = key.seal_workspace_key(old.user, old.workspace, &k) else {
            continue;
        };
        let new = serde_json::to_string(&new).map_err(AppError::internal)?;
        changed += tx.execute(
            "UPDATE workspaces SET sealed = ?3, sealed_to = ?4 WHERE user_id = ?1 AND id = ?2",
            params![uid, id, new, key.fingerprint],
        )?;
    }
    Ok(changed)
}

/// Re-encrypts one encrypted column for the new key.
fn reseal_column(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
    context: &str,
    (prev, key): (&SessionsKey, &SessionsKey),
) -> Result<usize, AppError> {
    let mut q = tx.prepare(&format!(
        "SELECT id, {column} FROM {table} WHERE key_fp = ?1"
    ))?;
    let rows: Vec<(String, Vec<u8>)> = q
        .query_map([&prev.fingerprint], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (id, sealed) in rows {
        let ctx = format!("{context}:{id}");
        let Some(plain) = prev.open_data(&ctx, &sealed) else {
            continue;
        };
        let new = key.seal_data(&ctx, &plain);
        changed += tx.execute(
            &format!("UPDATE {table} SET {column} = ?2, key_fp = ?3 WHERE id = ?1"),
            params![id, new, key.fingerprint],
        )?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn everything_kept_is_sealed_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = crate::db::open(dir.path(), &dir.path().join("x.db")).unwrap();
        // Only the columns under test matter here, not whose rows they are.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let old = SessionsKey::new(Zeroizing::new([1; 32]));
        let new = SessionsKey::new(Zeroizing::new([2; 32]));
        let (user, ws) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let key = WorkspaceKey::from_bytes([3; 32]);
        let sealed = old.seal_workspace_key(user, ws, &key).unwrap();
        c.execute(
            "INSERT INTO workspaces (user_id, id, state, key_fp, sealed, sealed_to, created)
             VALUES (?1, ?2, 'moved', ?3, ?4, ?5, 1)",
            params![
                user.to_string(),
                &ws.as_bytes()[..],
                key.fingerprint(),
                serde_json::to_string(&sealed).unwrap(),
                old.fingerprint
            ],
        )
        .unwrap();
        c.execute(
            "INSERT INTO snippet_runs (id, schedule_id, at, duration_ms, output, key_fp)
             VALUES ('r', 's', 1, 1, ?1, ?2)",
            params![old.seal_data("run:r", b"load 0.1"), old.fingerprint],
        )
        .unwrap();
        c.execute(
            "INSERT INTO account_unlocks (id, part, sealed, key_fp, created)
             VALUES ('u', ?1, x'00', ?2, 1)",
            params![
                old.seal_data("account-unlock:u", b"the part"),
                old.fingerprint
            ],
        )
        .unwrap();

        let tx = c.transaction().unwrap();
        assert_eq!(reseal(&tx, &old, &old).unwrap(), 0);
        assert_eq!(reseal(&tx, &old, &new).unwrap(), 3);
        tx.commit().unwrap();

        let (fp, json, to) = kept(&c, &user.to_string(), ws).unwrap().unwrap();
        assert_eq!((fp, to), (key.fingerprint(), new.fingerprint.clone()));
        let again: SealedWorkspaceKey = serde_json::from_str(&json).unwrap();
        assert_eq!(
            new.open_workspace_key(&again).unwrap().as_bytes(),
            key.as_bytes()
        );
        assert!(old.open_workspace_key(&again).is_err());
        for (sql, ctx, want) in [
            (
                "SELECT output, key_fp FROM snippet_runs",
                "run:r",
                &b"load 0.1"[..],
            ),
            (
                "SELECT part, key_fp FROM account_unlocks",
                "account-unlock:u",
                b"the part",
            ),
        ] {
            let (ct, fp): (Vec<u8>, String) = c
                .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(fp, new.fingerprint);
            assert_eq!(new.open_data(ctx, &ct).unwrap().as_slice(), want);
        }
    }
}
