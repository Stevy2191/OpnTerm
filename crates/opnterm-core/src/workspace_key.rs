// SPDX-License-Identifier: GPL-3.0-or-later
//! The record that carries a server workspace's key to the account's other
//! devices (#131). It is filed under the workspace, always sealed with the
//! account key, and never shown or exported.

use base64::{Engine, engine::general_purpose::STANDARD};
use opnterm_vault::WorkspaceKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ids::WorkspaceId;

/// The record id of a workspace's [`WorkspaceKeyRecord`]: the same on every
/// device, so a workspace has one.
pub fn workspace_key_id(ws: WorkspaceId) -> Uuid {
    Uuid::new_v5(&ws.0, b"opnterm workspace key")
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceKeyRecord {
    /// The 32 bytes in base64.
    pub key: String,
    /// [`WorkspaceKey::fingerprint`].
    pub fingerprint: String,
}

impl WorkspaceKeyRecord {
    pub fn new(k: &WorkspaceKey) -> Self {
        Self {
            key: STANDARD.encode(k.as_bytes()),
            fingerprint: k.fingerprint(),
        }
    }

    /// `None` if the record is damaged.
    pub fn key(&self) -> Option<WorkspaceKey> {
        let bytes = Zeroizing::new(STANDARD.decode(&self.key).ok()?);
        Some(WorkspaceKey::from_bytes(bytes.as_slice().try_into().ok()?))
    }
}

impl std::fmt::Debug for WorkspaceKeyRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceKeyRecord")
            .field("fingerprint", &self.fingerprint)
            .field("key", &format_args!("<redacted>"))
            .finish()
    }
}
