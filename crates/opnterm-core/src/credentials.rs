// SPDX-License-Identifier: GPL-3.0-or-later
//! The credentials library: labels, "used by" counts, and the edit dialog's
//! draft (secrets are never read back into the form).

use std::path::PathBuf;

use crate::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use crate::inherit::{Source, folder_chain, layers};
use crate::model::{Credential, CredentialChoice, CredentialKind, Host, Workspace};
use crate::repo::WorkspaceSnapshot;
use crate::secret::Secret;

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
        CredentialKind::AskEveryTime => "Ask each time".into(),
    }
}

/// The agent's product name, guessed from its socket path.
pub fn agent_name(socket: &std::path::Path) -> Option<&'static str> {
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
/// its folders (nearest first), the defaults for its device type, then the
/// workspace. `None` means app
/// default (ask every time).
pub fn winning_credential<'a>(
    host: &'a Host,
    snap: &'a WorkspaceSnapshot,
    ws: &'a Workspace,
) -> Option<(Source, &'a CredentialChoice)> {
    let chain = folder_chain(&snap.folders, host.folder);
    layers(host, &chain, &ws.defaults)
        .into_iter()
        .map(|(s, source)| (source, &s.credential))
        .find(|(_, c)| !matches!(c, CredentialChoice::Inherit))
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
    /// Hosts that get it from the defaults for their device type, if it is
    /// the default of one.
    pub kind_hosts: Option<usize>,
}

impl CredentialUsage {
    pub fn total_hosts(&self) -> usize {
        self.folders.iter().map(|(_, _, n)| n).sum::<usize>()
            + self.direct_hosts
            + self.workspace_hosts.unwrap_or(0)
            + self.kind_hosts.unwrap_or(0)
    }

    pub fn is_used(&self) -> bool {
        !self.folders.is_empty()
            || self.direct_hosts > 0
            || self.workspace_hosts.is_some()
            || self.kind_hosts.is_some()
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
        kind_hosts: ws
            .defaults
            .kinds
            .values()
            .any(|k| is_it(&k.credential))
            .then_some(0),
    };
    for h in &snap.hosts {
        match winning_credential(h, snap, ws) {
            Some((Source::Host, c)) if is_it(c) => usage.direct_hosts += 1,
            Some((Source::Folder(fid), c)) if is_it(c) => {
                if let Some(entry) = usage.folders.iter_mut().find(|(f, _, _)| *f == fid) {
                    entry.2 += 1;
                }
            }
            Some((Source::Kind, c)) if is_it(c) => {
                if let Some(n) = &mut usage.kind_hosts {
                    *n += 1;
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
    if let Some(n) = u.kind_hosts {
        parts.push(format!("Device type default \u{2192} {}", hosts_text(n)));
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
            SignInKind::AskEveryTime => "Ask each time",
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
    pub notes: String,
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
            notes: String::new(),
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
            notes: c.notes.clone(),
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
                    // A new key brings its own passphrase: an empty field
                    // means none, never the old key's passphrase.
                    (true, Some(_)) if !self.private_key.trim().is_empty() => None,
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
            notes: self.notes.trim().to_string(),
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

// ---- The Credentials page (page 4) ----

/// What the page needs to know about a stored private key. It is worked out
/// by the SSH layer (`opnterm_ssh::keys::key_info`), which `opnterm-core`
/// cannot depend on, and passed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
    /// `ssh-ed25519 AAAA… comment`.
    pub public_key: String,
    /// "ED25519", "RSA 4096"...
    pub algorithm: String,
    /// "SHA256:k9Qe…2mWx" (shortened).
    pub fingerprint: String,
}

/// The list's filter chips: All, Passwords, Keys, Agent. Ask-each-time
/// credentials appear only under All.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialFilter {
    All,
    Passwords,
    Keys,
    Agent,
}

impl CredentialFilter {
    pub const ALL: [CredentialFilter; 4] = [
        CredentialFilter::All,
        CredentialFilter::Passwords,
        CredentialFilter::Keys,
        CredentialFilter::Agent,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CredentialFilter::All => "All",
            CredentialFilter::Passwords => "Passwords",
            CredentialFilter::Keys => "Keys",
            CredentialFilter::Agent => "Agent",
        }
    }

    fn matches(self, k: &CredentialKind) -> bool {
        match self {
            CredentialFilter::All => true,
            CredentialFilter::Passwords => matches!(k, CredentialKind::VaultPassword { .. }),
            CredentialFilter::Keys => matches!(k, CredentialKind::VaultKey { .. }),
            CredentialFilter::Agent => matches!(k, CredentialKind::Agent { .. }),
        }
    }
}

/// One row of the credentials list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialRow {
    pub id: CredentialId,
    pub name: String,
    /// "Key \u{b7} ED25519 \u{b7} 11 hosts \u{b7} default for Servers".
    pub subtitle: String,
}

/// Where a credential is the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultFor {
    Workspace,
    /// A device type; the name is its key.
    Kind,
    Folder(FolderId),
}

/// Hosts that sign in with `id` (the credential that wins for them), by
/// name.
fn hosts_using(
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    id: CredentialId,
) -> Vec<(HostId, String)> {
    let mut out: Vec<(HostId, String)> = snap
        .hosts
        .iter()
        .filter(|h| {
            matches!(
                winning_credential(h, snap, ws),
                Some((_, CredentialChoice::Saved(x))) if *x == id
            )
        })
        .map(|h| (h.id, h.name.clone()))
        .collect();
    out.sort_by_key(|(_, n)| n.to_lowercase());
    out
}

fn defaults_of(
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    id: CredentialId,
) -> Vec<(DefaultFor, String)> {
    let is_it = |c: &CredentialChoice| matches!(c, CredentialChoice::Saved(x) if *x == id);
    let mut out = Vec::new();
    if is_it(&ws.defaults.credential) {
        out.push((DefaultFor::Workspace, ws.name.clone()));
    }
    let kinds = ws.defaults.kinds.iter();
    out.extend(
        kinds
            .filter(|(_, k)| is_it(&k.credential))
            .map(|(key, _)| (DefaultFor::Kind, key.clone())),
    );
    let mut folders: Vec<_> = snap
        .folders
        .iter()
        .filter(|f| is_it(&f.defaults.credential))
        .map(|f| (DefaultFor::Folder(f.id), f.name.clone()))
        .collect();
    folders.sort_by_key(|(_, n)| n.to_lowercase());
    out.extend(folders);
    out
}

fn kind_word(k: &CredentialKind) -> &'static str {
    match k {
        CredentialKind::VaultPassword { .. } => "Password",
        CredentialKind::VaultKey { .. } => "Key",
        CredentialKind::Agent { .. } => "SSH agent",
        CredentialKind::AskEveryTime => "Asks when you connect",
    }
}

/// The credentials of a workspace for the list: filtered, searched (name or
/// username, case-insensitive) and sorted by name. `key_info` reads a stored
/// private key (see [`KeyInfo`]).
pub fn credential_rows(
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    filter: CredentialFilter,
    query: &str,
    key_info: &dyn Fn(&str) -> Option<KeyInfo>,
) -> Vec<CredentialRow> {
    let q = query.trim().to_lowercase();
    let mut rows: Vec<CredentialRow> = snap
        .credentials
        .iter()
        .filter(|c| filter.matches(&c.kind))
        .filter(|c| {
            q.is_empty()
                || c.name.to_lowercase().contains(&q)
                || c.username.to_lowercase().contains(&q)
        })
        .map(|c| {
            let mut parts = vec![kind_word(&c.kind).to_string()];
            if let CredentialKind::VaultKey { private_key, .. } = &c.kind
                && let Some(info) = key_info(private_key.expose())
            {
                parts.push(info.algorithm);
            }
            let hosts = hosts_using(snap, ws, c.id).len();
            let defaults = defaults_of(snap, ws, c.id);
            if hosts == 0 && defaults.is_empty() {
                parts.push("Not used".into());
            } else {
                parts.push(hosts_text(hosts));
                if !defaults.is_empty() {
                    let names: Vec<&str> = defaults.iter().map(|(_, n)| n.as_str()).collect();
                    parts.push(format!("default for {}", names.join(", ")));
                }
            }
            CredentialRow {
                id: c.id,
                name: c.name.clone(),
                subtitle: parts.join(" \u{b7} "),
            }
        })
        .collect();
    rows.sort_by_key(|r| r.name.to_lowercase());
    rows
}

/// How many "Used by" hosts the detail lists before "+N more".
pub const USED_BY_SHOWN: usize = 8;

/// The right-hand pane for one credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialDetail {
    pub username: String,
    /// "ED25519 SHA256:k9Qe…2mWx \u{b7} passphrase saved", "Password saved",
    /// "SSH agent \u{b7} Bitwarden", "Asks when you connect".
    pub signs_in_with: String,
    pub public_key: Option<String>,
    /// The workspace or folders that use it as their default, with names.
    pub default_for: Vec<(DefaultFor, String)>,
    /// The first [`USED_BY_SHOWN`] hosts that sign in with it.
    pub used_by: Vec<(HostId, String)>,
    /// How many more there are ("+N more").
    pub used_by_more: usize,
    pub notes: String,
}

pub fn credential_detail(
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    id: CredentialId,
    key_info: &dyn Fn(&str) -> Option<KeyInfo>,
) -> Option<CredentialDetail> {
    let c = snap.credentials.iter().find(|c| c.id == id)?;
    let mut public_key = None;
    let signs_in_with = match &c.kind {
        CredentialKind::VaultPassword { .. } => {
            if c.kind.secret_missing() {
                "Password not saved".into()
            } else {
                "Password saved".into()
            }
        }
        CredentialKind::VaultKey {
            private_key,
            passphrase,
        } => {
            let mut s = match key_info(private_key.expose()) {
                Some(info) => {
                    public_key = Some(info.public_key);
                    format!("{} {}", info.algorithm, info.fingerprint)
                }
                None => "Key in vault".into(),
            };
            if passphrase.is_some() {
                s.push_str(" \u{b7} passphrase saved");
            }
            s
        }
        CredentialKind::Agent { .. } => signs_in_with(c),
        CredentialKind::AskEveryTime => "Asks when you connect".into(),
    };
    let mut used_by = hosts_using(snap, ws, id);
    let used_by_more = used_by.len().saturating_sub(USED_BY_SHOWN);
    used_by.truncate(USED_BY_SHOWN);
    Some(CredentialDetail {
        username: c.username.clone(),
        signs_in_with,
        public_key,
        default_for: defaults_of(snap, ws, id),
        used_by,
        used_by_more,
        notes: c.notes.clone(),
    })
}

/// The name for a copy of `name`: "X copy", then "X copy 2" and so on, the
/// first not already in `existing` (case-insensitive).
pub fn duplicate_name(existing: &[String], name: &str) -> String {
    let taken = |n: &str| existing.iter().any(|e| e.eq_ignore_ascii_case(n));
    let first = format!("{name} copy");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|i| format!("{name} copy {i}"))
        .find(|n| !taken(n))
        .expect("unbounded range")
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A POSIX `sh` command that adds `public_key` to the host's
/// `~/.ssh/authorized_keys` unless that exact line is already there, making
/// `~/.ssh` (700) and the file (600) as needed, and prints `added` or
/// `present`. Only the public key goes into it. It runs under `sh -c`, so
/// the user's login shell does not matter.
pub fn install_command(public_key: &str) -> String {
    let key = sh_quote(public_key.lines().next().unwrap_or("").trim());
    let script = format!(
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && \
         chmod 600 ~/.ssh/authorized_keys && \
         if grep -qxF -- {key} ~/.ssh/authorized_keys; then echo present; else \
         if [ -s ~/.ssh/authorized_keys ] && [ -n \"$(tail -c1 ~/.ssh/authorized_keys)\" ]; \
         then echo >> ~/.ssh/authorized_keys; fi; \
         printf '%s\\n' {key} >> ~/.ssh/authorized_keys && echo added; fi"
    );
    format!("sh -c {}", sh_quote(&script))
}

/// What [`install_command`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Added,
    AlreadyThere,
}

fn one_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 240 {
        let mut cut: String = line.chars().take(240).collect();
        cut.push('\u{2026}');
        cut
    } else {
        line
    }
}

/// Reads the result of running [`install_command`] (from the command's exit
/// status, stdout and stderr). A failure is the host's own message on one
/// line.
pub fn install_result(
    status: Option<u32>,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<InstallOutcome, String> {
    if status == Some(0) {
        let out = String::from_utf8_lossy(stdout);
        return match out.lines().map(str::trim).rfind(|l| !l.is_empty()) {
            Some("added") => Ok(InstallOutcome::Added),
            Some("present") => Ok(InstallOutcome::AlreadyThere),
            _ => Err("The host gave an answer OpnTerm did not expect.".into()),
        };
    }
    let msg = one_line(stderr);
    if !msg.is_empty() {
        return Err(msg);
    }
    let msg = one_line(stdout);
    if !msg.is_empty() {
        return Err(msg);
    }
    Err(match status {
        Some(n) => format!("The host answered with exit status {n}."),
        None => "The host closed the connection without an answer.".into(),
    })
}
