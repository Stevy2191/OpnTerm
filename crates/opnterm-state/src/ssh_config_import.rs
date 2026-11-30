// SPDX-License-Identifier: GPL-3.0-or-later
//! "Import SSH config": one row per host of `~/.ssh/config`, how it will
//! sign in, which ones you already have, and the credentials and hosts to
//! save for the ticked rows.
//!
//! Signing in follows what `ssh` itself would use:
//! - the first `IdentityFile` that is a readable key (or, with none listed,
//!   the first of `~/.ssh/id_ed25519`, `id_ecdsa`, `id_rsa` that exists);
//!   a key without a passphrase is copied into the encrypted vault, and a
//!   key with one is used through the SSH agent, which holds it unlocked;
//! - with no usable key, OpnTerm asks for the password when connecting.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, HostSettings, Protocol,
};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;

use crate::library::next_order_key;
use crate::ssh_config::{SshConfig, SshConfigHost};

/// The keys `ssh` tries when the config names none, in its order.
pub const DEFAULT_IDENTITIES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

/// A private key file larger than this is not read: it is not a key.
const MAX_KEY_BYTES: u64 = 64 * 1024;

/// The home folder and `~/.ssh/config` in it; `None` when the home folder
/// is unknown.
pub fn ssh_config_location() -> Option<(PathBuf, PathBuf)> {
    let home = dirs::home_dir()?;
    let config = home.join(".ssh").join("config");
    Some((home, config))
}

/// Your user name on this computer: what `ssh` uses when the config names
/// no `User`.
pub fn local_user_name() -> String {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|u| !u.is_empty()))
        .unwrap_or_else(|| "root".to_string())
}

/// Reads a private key file (at most 64 KB).
pub fn read_key_file(path: &Path) -> std::io::Result<String> {
    if std::fs::metadata(path)?.len() > MAX_KEY_BYTES {
        return Err(std::io::Error::other("the file is too large to be a key"));
    }
    std::fs::read_to_string(path)
}

/// What a private key file turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCheck {
    NoPassphrase,
    NeedsPassphrase,
    /// Not a private key OpnTerm can read.
    NotAKey,
}

/// How an imported host signs in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SignIn {
    /// The key file is copied into the vault.
    VaultKey(PathBuf),
    /// The key has a passphrase: the SSH agent signs with it.
    Agent(PathBuf),
    /// No usable key: OpnTerm asks for the password.
    Password,
}

/// One row of the import list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigRow {
    pub host: SshConfigHost,
    /// The config's `User`, else your user name on this computer (as ssh).
    pub user: String,
    pub sign_in: SignIn,
    /// The name of a saved host with the same address and port, if any.
    pub existing: Option<String>,
    /// Ticked for import. New hosts start ticked, saved ones unticked.
    pub selected: bool,
}

impl ConfigRow {
    /// `user@address`, with `:port` when it is not 22.
    pub fn target_text(&self) -> String {
        match self.host.port {
            Some(p) if p != 22 => format!("{}@{}:{p}", self.user, self.host.address),
            _ => format!("{}@{}", self.user, self.host.address),
        }
    }

    /// How it will sign in, for the list.
    pub fn sign_in_text(&self) -> String {
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string())
        };
        let mut s = match &self.sign_in {
            SignIn::VaultKey(p) => format!("Key {}, copied into the vault", name(p)),
            SignIn::Agent(p) => format!("SSH agent ({} has a passphrase)", name(p)),
            SignIn::Password => "Asks for the password".to_string(),
        };
        if self.host.uses_proxy {
            s.push_str(". Uses a jump host, which OpnTerm does not support yet: connects directly");
        }
        s
    }
}

/// Rows for the hosts of `config`, matched against the saved hosts of
/// `snap`. `check_key` reads a key file (`None` when it is missing or
/// unreadable).
pub fn config_rows(
    config: &SshConfig,
    snap: &WorkspaceSnapshot,
    home: &Path,
    local_user: &str,
    check_key: impl Fn(&Path) -> Option<KeyCheck>,
) -> Vec<ConfigRow> {
    config
        .hosts
        .iter()
        .map(|h| {
            let candidates: Vec<PathBuf> = if h.identity_files.is_empty() {
                DEFAULT_IDENTITIES
                    .iter()
                    .map(|n| home.join(".ssh").join(n))
                    .collect()
            } else {
                h.identity_files.clone()
            };
            let sign_in = candidates
                .into_iter()
                .find_map(|p| match check_key(&p)? {
                    KeyCheck::NoPassphrase => Some(SignIn::VaultKey(p)),
                    KeyCheck::NeedsPassphrase => Some(SignIn::Agent(p)),
                    KeyCheck::NotAKey => None,
                })
                .unwrap_or(SignIn::Password);
            let port = h.port.unwrap_or(22);
            let existing = snap
                .hosts
                .iter()
                .find(|e| {
                    e.protocol == Protocol::Ssh
                        && e.address.trim().eq_ignore_ascii_case(&h.address)
                        && e.effective_port() == Some(port)
                })
                .map(|e| e.name.clone());
            ConfigRow {
                user: h.user.clone().unwrap_or_else(|| local_user.to_string()),
                sign_in,
                selected: existing.is_none(),
                existing,
                host: h.clone(),
            }
        })
        .collect()
}

/// "Found 12 hosts (3 already saved)."
pub fn config_found_text(rows: &[ConfigRow]) -> String {
    let saved = rows.iter().filter(|r| r.existing.is_some()).count();
    let found = match rows.len() {
        0 => return "No hosts found: every Host line uses wildcards.".into(),
        1 => "Found 1 host".to_string(),
        n => format!("Found {n} hosts"),
    };
    match saved {
        0 => format!("{found}."),
        n => format!("{found} ({n} already saved)."),
    }
}

/// The import button's label: "Add 4 hosts".
pub fn config_add_label(rows: &[ConfigRow]) -> String {
    match rows.iter().filter(|r| r.selected).count() {
        1 => "Add 1 host".into(),
        n => format!("Add {n} hosts"),
    }
}

/// The credentials and hosts to save for the ticked rows: new hosts in
/// `folder` of `ws` after the hosts already there, each with its own sign-in
/// as a saved credential. A saved credential that already does the same
/// (same user, and the same key, agent or password) is reused, and rows that
/// sign in the same way share one new credential. `read_key` reads a key
/// file that is copied into the vault.
pub fn ssh_config_plan(
    rows: &[ConfigRow],
    ws: WorkspaceId,
    folder: Option<FolderId>,
    snap: &WorkspaceSnapshot,
    read_key: impl Fn(&Path) -> std::io::Result<String>,
) -> Result<(Vec<Credential>, Vec<Host>), String> {
    let mut new_creds: Vec<Credential> = Vec::new();
    let mut by_sign_in: HashMap<(String, SignIn), CredentialId> = HashMap::new();
    let mut key = next_order_key(snap, folder, false);
    let mut hosts = Vec::new();
    for r in rows.iter().filter(|r| r.selected) {
        let id = match by_sign_in.get(&(r.user.clone(), r.sign_in.clone())) {
            Some(id) => *id,
            None => {
                let kind =
                    match &r.sign_in {
                        SignIn::VaultKey(p) => CredentialKind::VaultKey {
                            private_key: Secret::from(read_key(p).map_err(|e| {
                                format!("Could not read the key {}: {e}", p.display())
                            })?),
                            passphrase: None,
                        },
                        SignIn::Agent(p) => CredentialKind::Agent {
                            socket: None,
                            key_hint: p.file_name().map(|n| n.to_string_lossy().to_string()),
                        },
                        SignIn::Password => CredentialKind::AskEveryTime,
                    };
                let id = match snap
                    .credentials
                    .iter()
                    .find(|c| c.username == r.user && same_kind(&c.kind, &kind))
                {
                    Some(c) => c.id,
                    None => {
                        let c = Credential {
                            id: CredentialId::new(),
                            workspace: ws,
                            name: credential_name(&r.user, &r.sign_in),
                            username: r.user.clone(),
                            domain: None,
                            kind,
                        };
                        let id = c.id;
                        new_creds.push(c);
                        id
                    }
                };
                by_sign_in.insert((r.user.clone(), r.sign_in.clone()), id);
                id
            }
        };
        hosts.push(Host {
            id: HostId::new(),
            workspace: ws,
            folder,
            name: r.host.alias.clone(),
            protocol: Protocol::Ssh,
            address: r.host.address.clone(),
            port: r.host.port.filter(|p| *p != 22),
            order_key: key.clone(),
            settings: HostSettings {
                credential: CredentialChoice::Saved(id),
                ..HostSettings::default()
            },
        });
        key = OrderKey::between(Some(&key), None);
    }
    Ok((new_creds, hosts))
}

/// "admin (id_ed25519)", "admin (SSH agent)", "admin (password)".
fn credential_name(user: &str, sign_in: &SignIn) -> String {
    match sign_in {
        SignIn::VaultKey(p) => format!(
            "{user} ({})",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "key".into())
        ),
        SignIn::Agent(_) => format!("{user} (SSH agent)"),
        SignIn::Password => format!("{user} (password)"),
    }
}

/// Whether a saved credential signs in the way `new` would.
fn same_kind(saved: &CredentialKind, new: &CredentialKind) -> bool {
    match (saved, new) {
        (
            CredentialKind::VaultKey { private_key: a, .. },
            CredentialKind::VaultKey { private_key: b, .. },
        ) => a.expose().trim() == b.expose().trim(),
        (CredentialKind::Agent { socket: None, .. }, CredentialKind::Agent { .. }) => true,
        (CredentialKind::AskEveryTime, CredentialKind::AskEveryTime) => true,
        _ => false,
    }
}
