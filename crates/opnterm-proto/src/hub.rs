// SPDX-License-Identifier: GPL-3.0-or-later
//! The server as the hub (#131): each server workspace has a key of its own,
//! and the apps hand it to the server so it can work with the workspace's
//! hosts. An app seals the key to the server's sessions key, bound to the
//! account and the workspace, and registers it at
//! [`crate::paths::WORKSPACES`].

use crate::B64;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Shown while the server can't open an account's workspaces.
pub const NOT_MOVED: &str = "Unlock once in the app to switch over.";
/// Shown by an app or a server that is too old for the other.
pub const UPDATE_TO_SYNC: &str = "Update OpnTerm to keep syncing.";
/// Asked once before the first hand-over, followed by the fingerprint of the
/// server's sessions key.
pub const HAND_OVER_QUESTION: &str = "Hand your server workspaces to this server? Its key: ";
/// What saying yes means, under the question.
pub const HAND_OVER_MEANS: &str = "The server can then read the hosts and logins in them, to connect for you, also with your devices off. Local workspaces are not included.";

/// The format of [`SealedWorkspaceKey`]s this version writes and reads.
pub const KEY_FORMAT: u32 = 1;

/// A workspace's key sealed to the server's sessions key. Its header is in
/// the clear and bound to the ciphertext.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedWorkspaceKey {
    pub format: u32,
    /// The fingerprint ([`crate::server_sessions::fingerprint`]) of the
    /// sessions key it is sealed to.
    pub key: String,
    /// The account it is for.
    pub user: Uuid,
    pub workspace: Uuid,
    /// The app's one-time X25519 public key.
    pub ephemeral: B64,
    /// `nonce (24) || ciphertext and tag`.
    pub sealed: B64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceState {
    /// Its items are being sealed again: both seals are accepted.
    Moving,
    /// Every item is sealed with the workspace's key.
    Moved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceRow {
    pub id: Uuid,
    pub state: WorkspaceState,
    /// The fingerprint of the workspace's key.
    pub key_fp: String,
    /// `false`: the server's copy is sealed to a sessions key it no longer
    /// has. An app hands the same key over again.
    pub server_can_open: bool,
}

/// `GET /v1/workspaces`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceList {
    /// Every server workspace of the account moved.
    pub moved: bool,
    pub workspaces: Vec<WorkspaceRow>,
    /// The server's sessions key (X25519 public key, 32 bytes). Check it
    /// against the pinned key before sealing anything to it.
    pub sessions_key: B64,
}

/// `PUT /v1/workspaces/{id}`, answered with its [`WorkspaceRow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub key_fp: String,
    pub sealed: SealedWorkspaceKey,
}

/// `POST /v1/workspaces/{id}/done`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoneResponse {
    pub workspace_moved: bool,
    pub account_moved: bool,
    /// Items that still have to be sealed again.
    pub left: u32,
}

#[cfg(feature = "seal")]
pub use sealing::{open_workspace_key, seal_workspace_key};

#[cfg(feature = "seal")]
mod sealing {
    use super::*;
    use crate::server_sessions::seal::{decrypt, derive, encrypt};
    use crate::server_sessions::{SealError, fingerprint, generate_secret, public_key};
    use curve25519_dalek::montgomery::MontgomeryPoint;
    use zeroize::Zeroizing;

    const INFO: &[u8] = b"opnterm workspace key v1";

    fn aad(s: &SealedWorkspaceKey) -> Vec<u8> {
        let mut a = Vec::with_capacity(160);
        a.extend_from_slice(INFO);
        a.extend_from_slice(&s.format.to_be_bytes());
        a.extend_from_slice(&(s.key.len() as u32).to_be_bytes());
        a.extend_from_slice(s.key.as_bytes());
        a.extend_from_slice(s.user.as_bytes());
        a.extend_from_slice(s.workspace.as_bytes());
        a.extend_from_slice(s.ephemeral.as_bytes());
        a
    }

    /// Seals workspace `ws`'s `key` to the server's public sessions key.
    pub fn seal_workspace_key(
        server: &[u8; 32],
        user: Uuid,
        ws: Uuid,
        key: &[u8; 32],
    ) -> Result<SealedWorkspaceKey, SealError> {
        let eph = generate_secret();
        let eph_public = public_key(&eph);
        let shared = MontgomeryPoint(*server).mul_clamped(*eph);
        let k = derive(&shared, &eph_public, server, INFO)?;
        let mut out = SealedWorkspaceKey {
            format: KEY_FORMAT,
            key: fingerprint(server),
            user,
            workspace: ws,
            ephemeral: B64(eph_public.to_vec()),
            sealed: B64(Vec::new()),
        };
        out.sealed = B64(encrypt(&k, &aad(&out), key));
        Ok(out)
    }

    /// Opens it with the server's private sessions key. One for another
    /// key, or with anything changed (header included), is `Unreadable`.
    pub fn open_workspace_key(
        secret: &[u8; 32],
        s: &SealedWorkspaceKey,
    ) -> Result<Zeroizing<[u8; 32]>, SealError> {
        if s.format != KEY_FORMAT {
            return Err(SealError::Format);
        }
        let server = public_key(secret);
        if s.key != fingerprint(&server) {
            return Err(SealError::Unreadable);
        }
        let eph: [u8; 32] = s
            .ephemeral
            .as_bytes()
            .try_into()
            .map_err(|_| SealError::Unreadable)?;
        let shared = MontgomeryPoint(eph).mul_clamped(*secret);
        let k = derive(&shared, &eph, &server, INFO).map_err(|_| SealError::Unreadable)?;
        let plain = decrypt(&k, &aad(s), s.sealed.as_bytes())?;
        let key: [u8; 32] = plain
            .as_slice()
            .try_into()
            .map_err(|_| SealError::Unreadable)?;
        Ok(Zeroizing::new(key))
    }
}
