// SPDX-License-Identifier: GPL-3.0-or-later
//! The credentials library: labels, "used by" counts, and the edit dialog's
//! draft (secrets are never read back into the form).

use std::path::PathBuf;

use opnterm_core::ids::{CredentialId, FolderId, WorkspaceId};
use opnterm_core::inherit::{Source, folder_chain};
use opnterm_core::model::{Credential, CredentialChoice, CredentialKind, Host, Workspace};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;

use crate::forms::{CredentialFieldError, CredentialForm};

/// "Signs in with" column text.
pub fn signs_in_with(c: &Credential) -> String {
    match &c.kind {
        CredentialKind::Agent { socket, .. } => match socket.as_deref().and_then(agent_name) {
            Some(name) => format!("SSH agent \u{b7} {name}"),
            None => "SSH agent".into(),
        },
        CredentialKind::VaultKey { .. } => "Key in vault".into(),
        CredentialKind::VaultPassword { .. } => "Password in vault".into(),
        CredentialKind::AskEveryTime => "Ask every time".into(),
    }
}

/// The agent's product name, guessed from its socket path.
pub(crate) fn agent_name(socket: &std::path::Path) -> Option<&'static str> {
    let s = socket.to_string_lossy().to_lowercase();
    if s.contains("bitwarden") {
        Some("Bitwarden")
    } else if s.contains("1password") {
        Some("1Password")
    } else {
        None
    }
}

/// The settings layer whose credential choice wins for `host`: the host,
/// its folders (nearest first), then the workspace. `None` means app
/// default (ask every time).
pub fn winning_credential<'a>(
    host: &'a Host,
    snap: &'a WorkspaceSnapshot,
    ws: &'a Workspace,
) -> Option<(Source, &'a CredentialChoice)> {
    if !matches!(host.settings.credential, CredentialChoice::Inherit) {
        return Some((Source::Host, &host.settings.credential));
    }
    for f in folder_chain(&snap.folders, host.folder) {
        if !matches!(f.defaults.credential, CredentialChoice::Inherit) {
            return Some((Source::Folder(f.id), &f.defaults.credential));
        }
    }
    if !matches!(ws.defaults.credential, CredentialChoice::Inherit) {
        return Some((Source::Workspace, &ws.defaults.credential));
    }
    None
}

/// Username to prefill when connecting asks for credentials: the winning
/// credential's username, even for an "ask every time" one.
pub fn username_hint(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> Option<String> {
    let name = match winning_credential(host, snap, ws)?.1 {
        CredentialChoice::Inherit => return None,
        CredentialChoice::Saved(id) => snap
            .credentials
            .iter()
            .find(|c| c.id == *id)?
            .username
            .clone(),
        CredentialChoice::Own(c) => c.username.clone(),
    };
    (!name.is_empty()).then_some(name)
}

/// Who uses a saved credential.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialUsage {
    /// Folders that set it as their default, with the hosts that get it
    /// from that folder.
    pub folders: Vec<(FolderId, String, usize)>,
    /// Hosts that pick it themselves.
    pub direct_hosts: usize,
    /// Hosts that get it from the workspace defaults, if it is the
    /// workspace default.
    pub workspace_hosts: Option<usize>,
}

impl CredentialUsage {
    pub fn total_hosts(&self) -> usize {
        self.folders.iter().map(|(_, _, n)| n).sum::<usize>()
            + self.direct_hosts
            + self.workspace_hosts.unwrap_or(0)
    }

    pub fn is_used(&self) -> bool {
        !self.folders.is_empty() || self.direct_hosts > 0 || self.workspace_hosts.is_some()
    }
}

pub fn credential_usage(
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    id: CredentialId,
) -> CredentialUsage {
    let is_it = |c: &CredentialChoice| matches!(c, CredentialChoice::Saved(x) if *x == id);
    let mut usage = CredentialUsage {
        folders: snap
            .folders
            .iter()
            .filter(|f| is_it(&f.defaults.credential))
            .map(|f| (f.id, f.name.clone(), 0))
            .collect(),
        direct_hosts: 0,
        workspace_hosts: is_it(&ws.defaults.credential).then_some(0),
    };
    for h in &snap.hosts {
        match winning_credential(h, snap, ws) {
            Some((Source::Host, c)) if is_it(c) => usage.direct_hosts += 1,
            Some((Source::Folder(fid), c)) if is_it(c) => {
                if let Some(entry) = usage.folders.iter_mut().find(|(f, _, _)| *f == fid) {
                    entry.2 += 1;
                }
            }
            Some((Source::Workspace, c)) if is_it(c) => {
                if let Some(n) = &mut usage.workspace_hosts {
                    *n += 1;
                }
            }
            _ => {}
        }
    }
    usage
}

/// "1 host" / "3 hosts".
pub fn hosts_text(n: usize) -> String {
    if n == 1 {
        "1 host".into()
    } else {
        format!("{n} hosts")
    }
}

/// "Used by" column text, e.g. "Folder “Network” → 14 hosts".
pub fn used_by_label(u: &CredentialUsage) -> String {
    if !u.is_used() {
        return "Not used".into();
    }
    let mut parts: Vec<String> = u
        .folders
        .iter()
        .map(|(_, name, n)| format!("Folder \u{201c}{name}\u{201d} \u{2192} {}", hosts_text(*n)))
        .collect();
    if let Some(n) = u.workspace_hosts {
        parts.push(format!("Workspace default \u{2192} {}", hosts_text(n)));
    }
    if u.direct_hosts > 0 {
        parts.push(hosts_text(u.direct_hosts));
    }
    parts.join(", ")
}

/// How a credential signs in, as chosen in the edit dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInKind {
    Password,
    Key,
    Agent,
    AskEveryTime,
}

impl SignInKind {
    pub const ALL: [SignInKind; 4] = [
        SignInKind::Password,
        SignInKind::Key,
        SignInKind::Agent,
        SignInKind::AskEveryTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SignInKind::Password => "Password",
            SignInKind::Key => "Private key",
            SignInKind::Agent => "SSH agent",
            SignInKind::AskEveryTime => "Ask every time",
        }
    }

    pub fn of(kind: &CredentialKind) -> SignInKind {
        match kind {
            CredentialKind::VaultPassword { .. } => SignInKind::Password,
            CredentialKind::VaultKey { .. } => SignInKind::Key,
            CredentialKind::Agent { .. } => SignInKind::Agent,
            CredentialKind::AskEveryTime => SignInKind::AskEveryTime,
        }
    }
}

/// The new/edit credential dialog's fields. Secret fields start empty when
/// editing; left empty, the stored secret is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialDraft {
    pub name: String,
    pub username: String,
    pub domain: String,
    pub sign_in: SignInKind,
    pub password: String,
    pub private_key: String,
    pub key_passphrase: String,
    pub socket: String,
    pub key_hint: String,
}

impl Default for CredentialDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            username: String::new(),
            domain: String::new(),
            sign_in: SignInKind::Password,
            password: String::new(),
            private_key: String::new(),
            key_passphrase: String::new(),
            socket: String::new(),
            key_hint: String::new(),
        }
    }
}

impl CredentialDraft {
    pub fn from_credential(c: &Credential) -> Self {
        let (socket, key_hint) = match &c.kind {
            CredentialKind::Agent { socket, key_hint } => (
                socket
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                key_hint.clone().unwrap_or_default(),
            ),
            _ => Default::default(),
        };
        Self {
            name: c.name.clone(),
            username: c.username.clone(),
            domain: c.domain.clone().unwrap_or_default(),
            sign_in: SignInKind::of(&c.kind),
            socket,
            key_hint,
            ..Self::default()
        }
    }

    /// Whether `base` already stores the secret this sign-in kind needs, so
    /// an empty field keeps it. An empty stored secret (stripped by a plain
    /// export) is missing, not kept.
    pub fn keeps_secret(&self, base: Option<&Credential>) -> bool {
        base.is_some_and(|b| !b.kind.secret_missing())
            && matches!(
                (self.sign_in, base.map(|b| &b.kind)),
                (
                    SignInKind::Password,
                    Some(CredentialKind::VaultPassword { .. })
                ) | (SignInKind::Key, Some(CredentialKind::VaultKey { .. }))
            )
    }

    pub fn validate(&self, base: Option<&Credential>) -> Vec<CredentialFieldError> {
        let mut errs = self.form().validate();
        let keep = self.keeps_secret(base);
        match self.sign_in {
            SignInKind::Password if self.password.is_empty() && !keep => {
                errs.push(CredentialFieldError::PasswordRequired)
            }
            SignInKind::Key if self.private_key.trim().is_empty() && !keep => {
                errs.push(CredentialFieldError::KeyRequired)
            }
            _ => {}
        }
        errs
    }

    fn form(&self) -> CredentialForm {
        CredentialForm {
            name: self.name.clone(),
            username: self.username.clone(),
            domain: self.domain.clone(),
            kind: CredentialKind::AskEveryTime,
        }
    }

    /// Builds the credential. With `base`, its id is kept, and so are its
    /// stored secrets where the matching field was left empty.
    pub fn to_credential(
        &self,
        base: Option<&Credential>,
        workspace: WorkspaceId,
    ) -> Result<Credential, Vec<CredentialFieldError>> {
        let errs = self.validate(base);
        if !errs.is_empty() {
            return Err(errs);
        }
        let mut form = self.form();
        form.normalize();
        let opt = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let kind = match self.sign_in {
            SignInKind::Password => match (self.password.is_empty(), base.map(|b| &b.kind)) {
                (true, Some(k @ CredentialKind::VaultPassword { .. })) => k.clone(),
                _ => CredentialKind::VaultPassword {
                    password: Secret::from(self.password.as_str()),
                },
            },
            SignInKind::Key => {
                let old = match base.map(|b| &b.kind) {
                    Some(CredentialKind::VaultKey {
                        private_key,
                        passphrase,
                    }) => Some((private_key, passphrase)),
                    _ => None,
                };
                let private_key = match (self.private_key.trim().is_empty(), old) {
                    (true, Some((k, _))) => k.clone(),
                    _ => Secret::from(self.private_key.trim().to_string()),
                };
                let passphrase = match (self.key_passphrase.is_empty(), old) {
                    (true, Some((_, p))) => p.clone(),
                    (true, None) => None,
                    (false, _) => Some(Secret::from(self.key_passphrase.as_str())),
                };
                CredentialKind::VaultKey {
                    private_key,
                    passphrase,
                }
            }
            SignInKind::Agent => CredentialKind::Agent {
                socket: opt(&self.socket).map(PathBuf::from),
                key_hint: opt(&self.key_hint),
            },
            SignInKind::AskEveryTime => CredentialKind::AskEveryTime,
        };
        Ok(Credential {
            id: base.map_or_else(CredentialId::new, |b| b.id),
            workspace,
            name: form.name,
            username: form.username,
            domain: (!form.domain.is_empty()).then_some(form.domain),
            kind,
        })
    }
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// The key type of a pasted private key, for "Private key set (ed25519)".
/// `None` when the text is not a PEM/OpenSSH private key. Only the
/// unencrypted public part of an OpenSSH key is looked at.
pub fn private_key_kind(pem: &str) -> Option<&'static str> {
    let t = pem.trim();
    let begin = t.lines().next()?.trim();
    if !begin.starts_with("-----BEGIN ") || !begin.ends_with("PRIVATE KEY-----") {
        return None;
    }
    if !t.lines().last()?.trim().starts_with("-----END ") {
        return None;
    }
    Some(match begin {
        "-----BEGIN RSA PRIVATE KEY-----" => "RSA",
        "-----BEGIN EC PRIVATE KEY-----" => "ECDSA",
        "-----BEGIN DSA PRIVATE KEY-----" => "DSA",
        "-----BEGIN OPENSSH PRIVATE KEY-----" => {
            let body: String = t
                .lines()
                .filter(|l| !l.trim().starts_with("-----"))
                .collect();
            let bytes = base64_decode(&body)?;
            let has = |n: &str| bytes.windows(n.len()).any(|w| w == n.as_bytes());
            if has("ssh-ed25519") {
                "ed25519"
            } else if has("ecdsa-sha2-") {
                "ECDSA"
            } else if has("ssh-rsa") {
                "RSA"
            } else if has("ssh-dss") {
                "DSA"
            } else {
                "OpenSSH"
            }
        }
        _ => "PEM",
    })
}

/// "Private key set (ed25519)".
pub fn private_key_label(pem: &str) -> String {
    match private_key_kind(pem) {
        Some(k) => format!("Private key set ({k})"),
        None => "Private key set".into(),
    }
}
