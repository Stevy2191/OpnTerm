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
//!
//! `ProxyJump` becomes "Connect through", `ProxyCommand` the host's proxy
//! command (which asks before it first runs, like any command that did not
//! come from this computer's editor), and the forward lines its forwards
//! (never started by importing).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, HostSettings, Inheritable, Protocol,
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

/// What a row's `ProxyJump` (or `ProxyCommand`) becomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowJump {
    /// Neither: a direct connection (or whatever its folder says).
    None,
    /// "Connect through" the host named `name`: another host in this file
    /// (`alias`, used when it is imported too) and/or a saved one.
    Through {
        name: String,
        alias: Option<String>,
        saved: Option<HostId>,
    },
    /// The jump host is neither saved nor in this file.
    Unknown(String),
    /// Several jump hosts in one line: set by hand after importing.
    Several(String),
    /// `ProxyCommand`: the command to run, its `%n`, `%d` and `%u` filled
    /// in.
    Command(String),
    /// A `ProxyCommand` OpnTerm cannot run (why): connects directly.
    CommandUnusable(String),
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
    /// Its jump host.
    pub jump: RowJump,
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
        match &self.jump {
            RowJump::None => {}
            RowJump::Through { name, .. } => s.push_str(&format!(". Connects through {name}")),
            RowJump::Unknown(spec) => s.push_str(&format!(
                ". Uses the jump host {spec}, which is neither saved nor in this file: \
                 connects directly"
            )),
            RowJump::Several(spec) => s.push_str(&format!(
                ". Uses several jump hosts ({spec}): set \u{201c}Connect through\u{201d} \
                 after importing"
            )),
            RowJump::Command(_) => s.push_str(
                ". Connects through its ProxyCommand (asks before running it the first time)",
            ),
            RowJump::CommandUnusable(why) => {
                s.push_str(&format!(". Its ProxyCommand {why}: connects directly"))
            }
        }
        match self.host.forwards.len() {
            0 => {}
            1 => s.push_str(". 1 forward"),
            n => s.push_str(&format!(". {n} forwards")),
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
                jump: row_jump(h, config, snap, home, local_user),
                host: h.clone(),
            }
        })
        .collect()
}

/// `[user@]host[:port]` (or `ssh://...`) -> host and port.
fn jump_target(spec: &str) -> (String, Option<u16>) {
    let spec = spec.trim().trim_start_matches("ssh://");
    let hostport = spec.rsplit_once('@').map_or(spec, |(_, h)| h);
    if let Some(rest) = hostport.strip_prefix('[') {
        // [v6]:port
        let (host, after) = rest.split_once(']').unwrap_or((rest, ""));
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.to_string(), port);
    }
    match hostport.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().ok()),
        _ => (hostport.to_string(), None),
    }
}

/// What `h`'s `ProxyJump` points at: a host in the same file (by alias, as
/// ssh reads it) and/or a saved host (by name, or by address and port).
fn row_jump(
    h: &SshConfigHost,
    config: &SshConfig,
    snap: &WorkspaceSnapshot,
    home: &Path,
    local_user: &str,
) -> RowJump {
    if let Some(spec) = &h.proxy_jump {
        if spec.contains(',') {
            return RowJump::Several(spec.clone());
        }
        let (name, port) = jump_target(spec);
        let in_file = config.hosts.iter().find(|c| c.alias == name);
        // Where it really connects: the file's HostName and Port, if listed.
        let (address, port) = match in_file {
            Some(c) => (c.address.clone(), port.or(c.port).unwrap_or(22)),
            None => (name.clone(), port.unwrap_or(22)),
        };
        let saved = snap
            .hosts
            .iter()
            .filter(|e| e.protocol == Protocol::Ssh)
            .find(|e| {
                (e.address.trim().eq_ignore_ascii_case(&address)
                    && e.effective_port() == Some(port))
                    || (in_file.is_none() && e.name.eq_ignore_ascii_case(&name))
            });
        return match (in_file, saved) {
            (None, None) => RowJump::Unknown(spec.clone()),
            (alias, saved) => RowJump::Through {
                name: saved.map_or_else(|| name.clone(), |e| e.name.clone()),
                alias: alias.map(|c| c.alias.clone()),
                saved: saved.map(|e| e.id),
            },
        };
    }
    match &h.proxy_command {
        Some(raw) => match import_proxy_command(raw, &h.alias, home, local_user) {
            Ok(c) => RowJump::Command(c),
            Err(why) => RowJump::CommandUnusable(why),
        },
        None => RowJump::None,
    }
}

/// A config's `ProxyCommand` as OpnTerm runs it: `%n` (the alias), `%d`
/// (the home folder) and `%u` (your user name) are filled in now; `%h`,
/// `%p`, `%r` and `%%` stay for connecting. Other tokens cannot be filled
/// in (the error says which, as "uses %C, which ...").
fn import_proxy_command(
    raw: &str,
    alias: &str,
    home: &Path,
    local_user: &str,
) -> Result<String, String> {
    let literal = |v: &str| v.replace('%', "%%");
    let mut out = String::new();
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(t @ ('%' | 'h' | 'p' | 'r')) => {
                out.push('%');
                out.push(t);
            }
            Some('n') => out.push_str(&literal(alias)),
            Some('d') => out.push_str(&literal(&home.to_string_lossy())),
            Some('u') => out.push_str(&literal(local_user)),
            Some(t) => return Err(format!("uses %{t}, which OpnTerm cannot fill in")),
            None => return Err("ends with %".into()),
        }
    }
    opnterm_core::proxy::validate_proxy_command(&out)
        .map_err(|e| format!("cannot be used: {e}"))?;
    Ok(out)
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
    // The new hosts' ids up front: one may connect through another.
    let new_ids: HashMap<&str, HostId> = rows
        .iter()
        .filter(|r| r.selected)
        .map(|r| (r.host.alias.as_str(), HostId::new()))
        .collect();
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
        let jump_host = match &r.jump {
            RowJump::Through { alias, saved, .. } => {
                match alias
                    .as_deref()
                    .and_then(|a| new_ids.get(a))
                    .or(saved.as_ref())
                {
                    Some(id) => Inheritable::Value(Some(*id)),
                    None => Inheritable::Inherit,
                }
            }
            _ => Inheritable::Inherit,
        };
        let proxy_command = match &r.jump {
            RowJump::Command(c) => Inheritable::Value(Some(c.clone())),
            _ => Inheritable::Inherit,
        };
        hosts.push(Host {
            id: new_ids[r.host.alias.as_str()],
            workspace: ws,
            folder,
            name: r.host.alias.clone(),
            protocol: Protocol::Ssh,
            address: r.host.address.clone(),
            port: r.host.port.filter(|p| *p != 22),
            order_key: key.clone(),
            settings: HostSettings {
                credential: CredentialChoice::Saved(id),
                jump_host,
                proxy_command,
                // Importing never starts them (start_tunnels stays off).
                forwards: r.host.forwards.clone(),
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
