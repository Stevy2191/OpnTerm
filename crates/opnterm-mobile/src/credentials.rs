// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved credentials on the phone (#103): the passwords and keys hosts
//! can share (add, edit, delete, which hosts use them), and a host signing
//! in with one.

use opnterm_core::ids::{CredentialId, WorkspaceId};
use opnterm_core::model::{Credential, CredentialChoice, CredentialKind};
use opnterm_core::secret::Secret;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

/// A saved credential, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CredentialInfo {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub username: String,
    /// "password", "key", "ask" or "other" (made on the desktop: an agent,
    /// a key file...).
    pub kind: String,
    /// It holds its password or key.
    pub has_secret: bool,
    pub public_key: Option<String>,
    /// The hosts that sign in with it, by name.
    pub used_by: Vec<String>,
}

/// A new credential, or changes to one (`id` set).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CredentialInput {
    pub id: Option<String>,
    /// Where a new one goes; ignored when editing.
    pub workspace_id: String,
    pub name: String,
    pub username: String,
    /// `None` keeps the saved password; `Some("")`: none (asked each time).
    pub password: Option<String>,
    /// A key instead of the password: `None` keeps it, `Some("")` removes it.
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
}

fn kind_of(k: &CredentialKind) -> (&'static str, bool, Option<String>) {
    match k {
        CredentialKind::VaultPassword { .. } => ("password", true, None),
        CredentialKind::VaultKey { private_key, .. } => (
            "key",
            true,
            opnterm_ssh::keys::public_key_shown(private_key.expose()),
        ),
        CredentialKind::AskEveryTime => ("ask", false, None),
        _ => ("other", !k.secret_missing(), None),
    }
}

/// The text asked before deleting credential `name`, used by `used_by`.
#[uniffi::export]
pub fn delete_credential_question(name: String, used_by: Vec<String>) -> String {
    if used_by.is_empty() {
        format!("Delete the credential \u{201c}{name}\u{201d} on every device?")
    } else {
        format!(
            "Delete the credential \u{201c}{name}\u{201d}? It is used by {}. Those hosts will have \
             no credential until you pick another.",
            used_by.join(", ")
        )
    }
}

#[uniffi::export]
impl Core {
    /// The saved credentials of the unlocked workspaces, by name.
    pub fn credentials(&self) -> Vec<CredentialInfo> {
        let data = self.data();
        let mut out = Vec::new();
        for w in data.workspaces().iter().filter(|w| data.is_unlocked(w.id)) {
            let Some(snap) = data.snapshot(w.id) else {
                continue;
            };
            for c in &snap.credentials {
                let (kind, has_secret, public_key) = kind_of(&c.kind);
                let mut used_by: Vec<String> = snap
                    .hosts
                    .iter()
                    .filter(|h| matches!(h.settings.credential, CredentialChoice::Saved(id) if id == c.id))
                    .map(|h| h.name.clone())
                    .collect();
                used_by.sort_by_key(|n| n.to_lowercase());
                out.push(CredentialInfo {
                    id: c.id.0.to_string(),
                    workspace_id: w.id.0.to_string(),
                    name: c.name.clone(),
                    username: c.username.clone(),
                    kind: kind.into(),
                    has_secret,
                    public_key,
                    used_by,
                });
            }
        }
        out.sort_by_key(|c| c.name.to_lowercase());
        out
    }

    /// Saves a credential; returns its id.
    pub fn save_credential(&self, input: CredentialInput) -> Result<String, MobileError> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(MobileError::Invalid("Enter a name".into()));
        }
        let mut data = self.data();
        let (ws, old) = match &input.id {
            Some(id) => {
                let cid = CredentialId(parse_id(id)?);
                let found = data
                    .workspaces()
                    .iter()
                    .filter(|w| data.is_unlocked(w.id))
                    .find_map(|w| {
                        data.snapshot(w.id)
                            .and_then(|s| s.credentials.iter().find(|c| c.id == cid).cloned())
                            .map(|c| (w.id, c))
                    })
                    .ok_or(MobileError::NotFound)?;
                (found.0, Some(found.1))
            }
            None => {
                let ws = WorkspaceId(parse_id(&input.workspace_id)?);
                if !data.is_unlocked(ws) {
                    return Err(MobileError::Locked);
                }
                (ws, None)
            }
        };
        let (old_password, old_key) = match old.as_ref().map(|c| &c.kind) {
            Some(CredentialKind::VaultPassword { password }) => (Some(password.clone()), None),
            Some(CredentialKind::VaultKey {
                private_key,
                passphrase,
            }) => (None, Some((private_key.clone(), passphrase.clone()))),
            _ => (None, None),
        };
        let passphrase = input
            .passphrase
            .as_ref()
            .map(|p| (!p.is_empty()).then(|| Secret::from(p.clone())));
        let key = match &input.private_key {
            Some(k) if k.trim().is_empty() => None,
            Some(k) => {
                let k = k.trim().to_string();
                let pass = passphrase.clone().flatten();
                opnterm_ssh::keys::public_key_of(&k, pass.as_ref().map(|p| p.expose()))
                    .map_err(crate::keys::key_error)?;
                Some((Secret::from(k), pass))
            }
            None => old_key.map(|(k, p)| (k, passphrase.clone().unwrap_or(p))),
        };
        let password = match input.password {
            Some(p) if p.is_empty() => None,
            Some(p) => Some(Secret::from(p)),
            None => old_password,
        };
        // A credential made on the desktop in a way the phone can't edit
        // (an agent, a key file) keeps its kind unless a secret is given.
        let kind = match (key, password, old.as_ref().map(|c| &c.kind)) {
            (Some((private_key, passphrase)), _, _) => CredentialKind::VaultKey {
                private_key,
                passphrase,
            },
            (None, Some(password), _) => CredentialKind::VaultPassword { password },
            (None, None, Some(k))
                if !matches!(
                    k,
                    CredentialKind::VaultPassword { .. } | CredentialKind::VaultKey { .. }
                ) && input.private_key.is_none() =>
            {
                k.clone()
            }
            (None, None, _) => CredentialKind::AskEveryTime,
        };
        let c = Credential {
            id: old.as_ref().map_or_else(CredentialId::new, |c| c.id),
            workspace: ws,
            name,
            username: input.username.trim().to_string(),
            domain: old.and_then(|c| c.domain),
            kind,
        };
        data.save_credential(&c)?;
        Ok(c.id.0.to_string())
    }

    /// Deletes a saved credential; the hosts using it have none after.
    pub fn delete_credential(&self, id: String) -> Result<(), MobileError> {
        let cid = CredentialId(parse_id(&id)?);
        let mut data = self.data();
        let ws = data
            .workspaces()
            .iter()
            .filter(|w| data.is_unlocked(w.id))
            .find(|w| {
                data.snapshot(w.id)
                    .is_some_and(|s| s.credentials.iter().any(|c| c.id == cid))
            })
            .map(|w| w.id)
            .ok_or(MobileError::NotFound)?;
        data.delete(ws, cid.0)?;
        Ok(())
    }
}
