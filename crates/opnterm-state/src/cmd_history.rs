// SPDX-License-Identifier: GPL-3.0-or-later
//! Command history (#105) on this device: one file per workspace beside
//! the store, sealed with that workspace's vault, never synced. A locked
//! workspace's history can't be read.

use std::path::PathBuf;

use opnterm_core::cmd_history::CommandHistory;
use opnterm_core::ids::WorkspaceId;
use opnterm_vault::UnlockedVault;
use uuid::Uuid;
use zeroize::Zeroizing;

/// Bumped if the sealed layout changes.
const VERSION: u64 = 1;

/// The id the file is sealed under: derived from the workspace, so it is
/// never a synced record's (those are random) and one workspace's file
/// can't pass for another's.
fn item_id(ws: WorkspaceId) -> Uuid {
    Uuid::new_v5(&ws.0, b"opnterm command history v1")
}

/// `history` sealed for workspace `ws`.
pub fn seal(vault: &UnlockedVault, ws: WorkspaceId, history: &CommandHistory) -> Vec<u8> {
    let json = Zeroizing::new(serde_json::to_vec(history).unwrap_or_default());
    vault.encrypt_item(item_id(ws), VERSION, &json)
}

/// A sealed file read back; `None` if it doesn't open (another vault, or
/// damaged).
pub fn open(vault: &UnlockedVault, ws: WorkspaceId, sealed: &[u8]) -> Option<CommandHistory> {
    let json = Zeroizing::new(vault.decrypt_item(item_id(ws), VERSION, sealed).ok()?);
    serde_json::from_slice(&json).ok()
}

/// Where the files are.
pub fn dir() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join("command-history"))
}

/// Workspace `ws`'s file.
pub fn file(ws: WorkspaceId) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{}.sealed", ws.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KDF: opnterm_vault::KdfParams = opnterm_vault::KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    #[test]
    fn sealed_per_workspace() {
        let (vault, _, _) = opnterm_vault::create_vault("a long password here", KDF).unwrap();
        let (other, _, _) = opnterm_vault::create_vault("another password here", KDF).unwrap();
        let (ws, ws2) = (WorkspaceId(Uuid::new_v4()), WorkspaceId(Uuid::new_v4()));
        let mut h = CommandHistory::default();
        h.add("host", "sudo systemctl restart nginx", 5);
        let sealed = seal(&vault, ws, &h);
        assert!(
            !String::from_utf8_lossy(&sealed).contains("nginx"),
            "the file is not readable"
        );
        assert_eq!(open(&vault, ws, &sealed), Some(h));
        assert_eq!(open(&vault, ws2, &sealed), None, "another workspace's");
        assert_eq!(open(&other, ws, &sealed), None, "another vault");
        assert_eq!(open(&vault, ws, b"junk"), None);
    }
}
