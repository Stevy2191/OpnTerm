// SPDX-License-Identifier: GPL-3.0-or-later
//! The sign-in of a server workspace, kept as a vault-encrypted record so
//! the refresh token is only usable while the workspace is unlocked.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::repo::WorkspaceRepo;
use crate::secret::Secret;
use crate::store::{RecordKind, StoreError};

/// One per server workspace. Not part of [`crate::repo::WorkspaceSnapshot`]
/// (nor exports): only the sign-in code reads it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerSessionRecord {
    pub email: String,
    pub user_id: Uuid,
    pub refresh_token: Secret,
    pub device_name: String,
}

impl std::fmt::Debug for ServerSessionRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSessionRecord")
            .field("email", &self.email)
            .field("user_id", &self.user_id)
            .field("refresh_token", &"<redacted>")
            .field("device_name", &self.device_name)
            .finish()
    }
}

impl WorkspaceRepo<'_> {
    fn session_rows(&self) -> Result<Vec<(Uuid, ServerSessionRecord)>, StoreError> {
        self.load_with_ids(RecordKind::ServerSession)
    }

    /// The stored sign-in, if any.
    pub fn server_session(&self) -> Result<Option<ServerSessionRecord>, StoreError> {
        Ok(self.session_rows()?.into_iter().next().map(|(_, s)| s))
    }

    /// Saves the sign-in, replacing the stored one (same record, new version).
    /// The record gets a random id: the workspace id is taken by the
    /// workspace defaults.
    pub fn save_server_session(&self, s: &ServerSessionRecord) -> Result<(), StoreError> {
        let id = self
            .session_rows()?
            .into_iter()
            .next()
            .map_or_else(Uuid::new_v4, |(id, _)| id);
        self.save(RecordKind::ServerSession, id, s)
    }

    /// Forgets the sign-in (the payload is replaced by an encrypted tombstone).
    pub fn delete_server_session(&self) -> Result<(), StoreError> {
        for (id, _) in self.session_rows()? {
            self.delete(id)?;
        }
        Ok(())
    }
}
