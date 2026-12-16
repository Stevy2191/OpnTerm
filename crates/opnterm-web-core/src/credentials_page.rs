// SPDX-License-Identifier: GPL-3.0-or-later
//! The Credentials page (page 4) for the web client: the shared list rows,
//! filter, detail, duplicate name, key generation and install command, with
//! the SSH layer's key reader wired in. The logic is
//! `opnterm_core::credentials`; nothing here is web-specific.

use opnterm_core::ids::CredentialId;

use crate::view::WorkspaceView;

pub use opnterm_core::credentials::{
    CredentialDetail, CredentialFilter, CredentialRow, DefaultFor, InstallOutcome, KeyInfo,
    USED_BY_SHOWN, duplicate_name, install_command, install_result,
};
pub use opnterm_ssh::keys::{GeneratedKey, KeyType, fingerprint_of, generate_key, key_info};

/// The list: filtered by the chip, searched by name or username, by name.
pub fn rows(ws: &WorkspaceView, filter: CredentialFilter, query: &str) -> Vec<CredentialRow> {
    opnterm_core::credentials::credential_rows(
        &ws.snapshot(),
        ws.workspace_ref(),
        filter,
        query,
        &key_info,
    )
}

/// The right-hand pane of one credential.
pub fn detail(ws: &WorkspaceView, id: CredentialId) -> Option<CredentialDetail> {
    opnterm_core::credentials::credential_detail(&ws.snapshot(), ws.workspace_ref(), id, &key_info)
}

/// "X copy", "X copy 2"... for Duplicate, among this workspace's credentials.
pub fn copy_name(ws: &WorkspaceView, name: &str) -> String {
    let existing: Vec<String> = ws.credentials.iter().map(|c| c.name.clone()).collect();
    duplicate_name(&existing, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_make_and_install_commands_are_reachable_from_the_web_core() {
        let k = generate_key(KeyType::Ed25519, "me@web", None).unwrap();
        assert!(k.public_key.ends_with(" me@web"));
        assert!(install_command(&k.public_key).contains(&k.public_key));
        assert_eq!(key_info(&k.private_key).unwrap().fingerprint, k.fingerprint);
    }
}
