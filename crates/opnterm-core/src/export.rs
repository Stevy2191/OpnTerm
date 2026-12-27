// SPDX-License-Identifier: GPL-3.0-or-later
//! `.opnterm` import/export. See `docs/export-format.md`.
use crate::ids::{CredentialId, FolderId, HostId, NetworkId, SnippetId};
use crate::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Inheritable,
    Protocol, Snippet,
};
use crate::network::Network;
use crate::order::OrderKey;
#[cfg(feature = "sqlite")]
use crate::repo::WorkspaceRepo;
use crate::repo::{KnownHostEntry, WorkspaceSnapshot};
use crate::secret::Secret;
use crate::store::StoreError;
use opnterm_vault::{VaultError, open_with_passphrase, seal_with_passphrase};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAGIC: &[u8; 8] = b"OPNTERM\0";
const HEADER_LEN: usize = 8 + 2 + 1;
/// The newest format this version reads. A file is written with the oldest
/// that says what is in it, so older versions keep reading most files.
pub const FORMAT_VERSION: u16 = 2;
/// The format before PowerShell hosts.
pub(crate) const FORMAT_BEFORE_WINRM: u16 = 1;
const FLAG_ENCRYPTED: u8 = 1;
pub const MIN_PASSPHRASE_CHARS: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub folders: Vec<FolderId>,
    pub hosts: Vec<HostId>,
}

#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub include_secrets: bool,
    pub passphrase: Option<Secret>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportBundle {
    pub format: u16,
    pub app_version: String,
    pub folders: Vec<Folder>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub known_hosts: Vec<KnownHostEntry>,
    pub needs_secret: Vec<CredentialId>,
    /// Added in 0.2.0; files from older versions have none.
    #[serde(default)]
    pub snippets: Vec<Snippet>,
    /// WireGuard networks, never with a device's key (those are not in the
    /// snapshot at all). Files from before networks have none.
    #[serde(default)]
    pub networks: Vec<Network>,
    /// The script library (#18). Files from before 0.5.0 have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<crate::scripts::Script>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    NotAnOpntermFile,
    NewerFormat { found: u16, supported: u16 },
    PassphraseRequired,
    WrongPassphrase,
    PassphraseTooShort,
    Json(String),
    Store(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnOpntermFile => write!(f, "this is not an OpnTerm export file"),
            Self::NewerFormat { found, supported } => write!(
                f,
                "this file was exported by a newer OpnTerm (format {found}, this version supports up to {supported})"
            ),
            Self::PassphraseRequired => write!(f, "a passphrase is required"),
            Self::WrongPassphrase => write!(f, "wrong passphrase, or the file is corrupted"),
            Self::PassphraseTooShort => write!(
                f,
                "the passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
            ),
            Self::Json(e) => write!(f, "invalid export contents: {e}"),
            Self::Store(e) => write!(f, "could not save imported data: {e}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<StoreError> for ExportError {
    fn from(e: StoreError) -> Self {
        Self::Store(e.to_string())
    }
}

fn strip_credential(c: &mut Credential, needs: &mut Vec<CredentialId>) {
    let stripped = match &mut c.kind {
        CredentialKind::VaultPassword { password } => {
            *password = Secret::from("");
            true
        }
        CredentialKind::VaultKey {
            private_key,
            passphrase,
        } => {
            *private_key = Secret::from("");
            if passphrase.is_some() {
                *passphrase = Some(Secret::from(""));
            }
            true
        }
        CredentialKind::Agent { .. } | CredentialKind::AskEveryTime => false,
    };
    if stripped && !needs.contains(&c.id) {
        needs.push(c.id);
    }
}

fn strip_settings(s: &mut HostSettings, needs: &mut Vec<CredentialId>) {
    if let CredentialChoice::Own(c) = &mut s.credential {
        strip_credential(c, needs);
    }
    // A plain file never carries the sudo password; it is typed again.
    s.about.sudo_password = None;
}

fn network_ref(s: &HostSettings) -> Option<NetworkId> {
    match s.network {
        Inheritable::Value(id) => id,
        Inheritable::Inherit => None,
    }
}

fn saved_ref(s: &HostSettings) -> Option<CredentialId> {
    match s.credential {
        CredentialChoice::Saved(id) => Some(id),
        _ => None,
    }
}

pub fn export(
    snapshot: &WorkspaceSnapshot,
    selection: &Selection,
    opts: &ExportOptions,
) -> Result<Vec<u8>, ExportError> {
    let passphrase = match &opts.passphrase {
        Some(p) => {
            if p.expose().chars().count() < MIN_PASSPHRASE_CHARS {
                return Err(ExportError::PassphraseTooShort);
            }
            Some(p)
        }
        None if opts.include_secrets => return Err(ExportError::PassphraseRequired),
        None => None,
    };
    let bundle = export_bundle(snapshot, selection, opts.include_secrets);
    let format = bundle.format;
    // Through a `Value`, as the web page writes records: one serializer
    // for the model in its bundle, not two.
    let value = serde_json::to_value(&bundle).map_err(|e| ExportError::Json(e.to_string()))?;
    let json = serde_json::to_vec(&value);
    crate::json::wipe(value);
    let json = json.map_err(|e| ExportError::Json(e.to_string()))?;

    let mut out = Vec::with_capacity(HEADER_LEN + json.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&format.to_be_bytes());
    match passphrase {
        Some(p) => {
            out.push(FLAG_ENCRYPTED);
            out.extend_from_slice(&seal_with_passphrase(p.expose(), &json));
        }
        None => {
            out.push(0);
            out.extend_from_slice(&json);
        }
    }
    Ok(out)
}

/// The folders and hosts of `selection`: everything when it is empty, else
/// what was picked and all inside it.
fn selected(snapshot: &WorkspaceSnapshot, selection: &Selection) -> (Vec<Folder>, Vec<Host>) {
    if selection.folders.is_empty() && selection.hosts.is_empty() {
        return (snapshot.folders.clone(), snapshot.hosts.clone());
    }
    let mut included: HashSet<FolderId> = HashSet::new();
    let mut stack: Vec<FolderId> = selection.folders.clone();
    while let Some(id) = stack.pop() {
        if included.insert(id) {
            stack.extend(
                snapshot
                    .folders
                    .iter()
                    .filter(|f| f.parent == Some(id))
                    .map(|f| f.id),
            );
        }
    }
    let folders = snapshot
        .folders
        .iter()
        .filter(|f| included.contains(&f.id))
        .cloned()
        .collect();
    let hosts = snapshot
        .hosts
        .iter()
        .filter(|h| {
            selection.hosts.contains(&h.id) || h.folder.is_some_and(|f| included.contains(&f))
        })
        .cloned()
        .collect();
    (folders, hosts)
}

/// What [`export`] writes, in memory (`include_secrets`: keep passwords
/// and keys). Copying between workspaces of this computer uses it
/// directly, so nothing is written to disk. Hosts of a type only a newer
/// OpnTerm knows are left out ([`newer_hosts`]).
pub fn export_bundle(
    snapshot: &WorkspaceSnapshot,
    selection: &Selection,
    include_secrets: bool,
) -> ExportBundle {
    let whole = selection.folders.is_empty() && selection.hosts.is_empty();
    let (mut folders, mut hosts) = selected(snapshot, selection);
    hosts.retain(|h| h.protocol != Protocol::Unknown);

    // Detach anything whose parent is not part of the export.
    let folder_ids: HashSet<FolderId> = folders.iter().map(|f| f.id).collect();
    for f in &mut folders {
        if f.parent.is_some_and(|p| !folder_ids.contains(&p)) {
            f.parent = None;
        }
    }
    for h in &mut hosts {
        if h.folder.is_some_and(|p| !folder_ids.contains(&p)) {
            h.folder = None;
        }
    }

    let mut credentials: Vec<Credential> = if whole {
        snapshot.credentials.clone()
    } else {
        let wanted: HashSet<CredentialId> = folders
            .iter()
            .filter_map(|f| saved_ref(&f.defaults))
            .chain(hosts.iter().filter_map(|h| saved_ref(&h.settings)))
            .collect();
        snapshot
            .credentials
            .iter()
            .filter(|c| wanted.contains(&c.id))
            .cloned()
            .collect()
    };

    // Part of a workspace: the networks its folders and hosts use.
    let networks: Vec<Network> = if whole {
        snapshot.networks.clone()
    } else {
        let wanted: HashSet<NetworkId> = folders
            .iter()
            .filter_map(|f| network_ref(&f.defaults))
            .chain(hosts.iter().filter_map(|h| network_ref(&h.settings)))
            .collect();
        snapshot
            .networks
            .iter()
            .filter(|n| wanted.contains(&n.id))
            .cloned()
            .collect()
    };

    let known_hosts: Vec<KnownHostEntry> = if whole {
        snapshot.known_hosts.clone()
    } else {
        let addrs: HashSet<String> = hosts.iter().map(|h| h.address.to_lowercase()).collect();
        snapshot
            .known_hosts
            .iter()
            .filter(|k| addrs.contains(&k.host.to_lowercase()))
            .cloned()
            .collect()
    };

    let mut needs_secret = Vec::new();
    if !include_secrets {
        for c in &mut credentials {
            strip_credential(c, &mut needs_secret);
        }
        for f in &mut folders {
            strip_settings(&mut f.defaults, &mut needs_secret);
        }
        for h in &mut hosts {
            strip_settings(&mut h.settings, &mut needs_secret);
        }
    }

    ExportBundle {
        format: if hosts.iter().any(|h| h.protocol == Protocol::WinRm) {
            FORMAT_VERSION
        } else {
            FORMAT_BEFORE_WINRM
        },
        app_version: crate::VERSION.to_owned(),
        folders,
        hosts,
        credentials,
        known_hosts,
        needs_secret,
        // Snippets belong to the workspace, not to a folder or host.
        snippets: if whole {
            snapshot.snippets.clone()
        } else {
            Vec::new()
        },
        networks,
        // Scripts belong to the workspace too.
        scripts: if whole {
            snapshot.scripts.clone()
        } else {
            Vec::new()
        },
    }
}

/// How many hosts of `selection` an export leaves out, because only a newer
/// OpnTerm knows their type.
pub fn newer_hosts(snapshot: &WorkspaceSnapshot, selection: &Selection) -> usize {
    let hosts = selected(snapshot, selection).1;
    hosts
        .iter()
        .filter(|h| h.protocol == Protocol::Unknown)
        .count()
}

/// Said where [`newer_hosts`] are left out.
pub fn left_out_text(hosts: usize) -> Option<String> {
    match hosts {
        0 => None,
        1 => Some("1 host needs a newer OpnTerm and is left out.".into()),
        n => Some(format!("{n} hosts need a newer OpnTerm and are left out.")),
    }
}

pub fn read_export(bytes: &[u8], passphrase: Option<&str>) -> Result<ExportBundle, ExportError> {
    if bytes.len() < HEADER_LEN || &bytes[..8] != MAGIC {
        return Err(ExportError::NotAnOpntermFile);
    }
    let found = u16::from_be_bytes([bytes[8], bytes[9]]);
    if found == 0 {
        return Err(ExportError::NotAnOpntermFile);
    }
    if found > FORMAT_VERSION {
        return Err(ExportError::NewerFormat {
            found,
            supported: FORMAT_VERSION,
        });
    }
    let flags = bytes[10];
    let payload = &bytes[HEADER_LEN..];
    let json = if flags & FLAG_ENCRYPTED != 0 {
        let p = passphrase.ok_or(ExportError::PassphraseRequired)?;
        open_with_passphrase(p, payload).map_err(|e| match e {
            VaultError::Malformed => ExportError::NotAnOpntermFile,
            _ => ExportError::WrongPassphrase,
        })?
    } else {
        payload.to_vec()
    };
    let bundle: ExportBundle =
        // Through a `Value`, as the web page reads records (see `export`).
        // (`from_value` moves the strings into the bundle, so the `Value`
        // leaves no copy of a secret behind.)
        serde_json::from_slice::<serde_json::Value>(&json)
            .and_then(serde_json::from_value)
            .map_err(|e| ExportError::Json(e.to_string()))?;
    if bundle.format > FORMAT_VERSION {
        return Err(ExportError::NewerFormat {
            found: bundle.format,
            supported: FORMAT_VERSION,
        });
    }
    Ok(bundle)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    Skip,
    Replace,
    KeepBoth,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportPreview {
    pub folders: usize,
    pub hosts: usize,
    pub credentials: usize,
    /// (incoming host, existing host)
    pub conflicts: Vec<(HostId, HostId)>,
    pub needs_secret: usize,
    /// Known-host entries in the bundle that conflict with what is already
    /// trusted: a different fingerprint for a pinned key, or a key of a new
    /// type for a host that already has a pinned key. These are never
    /// imported (a pin is not overwritten, and a key type swap must be
    /// confirmed when connecting).
    pub known_host_mismatches_skipped: usize,
    /// Known-host entries for hosts and ports with no pinned key yet. They
    /// are trusted only when the import is asked to (`trust_host_keys`).
    pub new_host_keys: usize,
    pub snippets: usize,
    /// Snippets with the same name and body as an existing one (skipped).
    pub snippet_duplicates: usize,
    pub networks: usize,
    /// Networks already here (same endpoint, key and addresses): hosts
    /// from the file use the existing one.
    pub network_duplicates: usize,
    pub scripts: usize,
    /// Scripts with the same name and text as an existing one (skipped).
    pub script_duplicates: usize,
}

fn same_pin_key(a: &KnownHostEntry, b: &KnownHostEntry) -> bool {
    same_endpoint(a, b) && a.algorithm == b.algorithm
}

fn same_endpoint(a: &KnownHostEntry, b: &KnownHostEntry) -> bool {
    a.host.to_lowercase() == b.host.to_lowercase() && a.port == b.port
}

/// Sorts the bundle's known-host entries against the existing pins:
/// returns the entries that are new (once each) and how many conflict.
/// An entry already pinned with the same fingerprint is neither.
fn classify_pins<'a>(
    incoming: &'a [KnownHostEntry],
    existing: &[KnownHostEntry],
) -> (Vec<&'a KnownHostEntry>, usize) {
    let mut new: Vec<&KnownHostEntry> = Vec::new();
    let mut conflicts = 0;
    for k in incoming {
        if let Some(e) = existing.iter().find(|e| same_pin_key(e, k)) {
            if e.fingerprint_sha256 != k.fingerprint_sha256 {
                conflicts += 1;
            }
        } else if existing.iter().any(|e| same_endpoint(e, k)) {
            // A new key type for a host we already trust: importing it
            // would skip the "key type changed" warning on connect.
            conflicts += 1;
        } else if !new.iter().any(|n| same_pin_key(n, k)) {
            new.push(k);
        }
    }
    (new, conflicts)
}

pub fn preview_import(bundle: &ExportBundle, existing: &WorkspaceSnapshot) -> ImportPreview {
    let pins = classify_pins(&bundle.known_hosts, &existing.known_hosts);
    let conflicts = bundle
        .hosts
        .iter()
        .filter_map(|h| {
            existing
                .hosts
                .iter()
                // A host of a newer type can't be replaced.
                .filter(|e| e.protocol != Protocol::Unknown)
                .find(|e| e.name.to_lowercase() == h.name.to_lowercase() && e.address == h.address)
                .map(|e| (h.id, e.id))
        })
        .collect();
    ImportPreview {
        folders: bundle.folders.len(),
        hosts: bundle.hosts.len(),
        credentials: bundle.credentials.len(),
        conflicts,
        needs_secret: bundle.needs_secret.len(),
        known_host_mismatches_skipped: pins.1,
        new_host_keys: pins.0.len(),
        snippets: bundle.snippets.len(),
        snippet_duplicates: bundle
            .snippets
            .iter()
            .filter(|s| existing.snippets.iter().any(|e| same_snippet(e, s)))
            .count(),
        networks: bundle.networks.len(),
        network_duplicates: bundle
            .networks
            .iter()
            .filter(|n| existing.networks.iter().any(|e| same_network(e, n)))
            .count(),
        scripts: bundle.scripts.len(),
        script_duplicates: bundle
            .scripts
            .iter()
            .filter(|s| existing.scripts.iter().any(|e| same_script(e, s)))
            .count(),
    }
}

/// The same WireGuard network: the same endpoint and peer key, and the
/// same addresses for this side.
fn same_network(a: &Network, b: &Network) -> bool {
    a.peer.public_key == b.peer.public_key
        && a.peer.endpoint.to_lowercase() == b.peer.endpoint.to_lowercase()
        && a.addresses == b.addresses
}

fn same_script(a: &crate::scripts::Script, b: &crate::scripts::Script) -> bool {
    a.name.to_lowercase() == b.name.to_lowercase() && a.body == b.body
}

fn same_snippet(a: &Snippet, b: &Snippet) -> bool {
    a.name.to_lowercase() == b.name.to_lowercase() && a.body == b.body
}

/// Imports `bundle`. Host keys from the file are trusted only with
/// `trust_host_keys`: a file can come from anyone, and a trusted key means
/// OpnTerm connects without asking. Existing pins are never changed.
#[cfg(feature = "sqlite")]
pub fn apply_import(
    bundle: ExportBundle,
    repo: &WorkspaceRepo,
    target_folder: Option<FolderId>,
    policy: ConflictPolicy,
    trust_host_keys: bool,
) -> Result<ImportPreview, ExportError> {
    apply_import_mapped(bundle, repo, target_folder, policy, trust_host_keys).map(|(p, _)| p)
}

/// Where an import put the file's credentials and hosts (old id → new
/// id), so settings that refer to them from outside the bundle (a
/// restored workspace's defaults) can follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportMaps {
    pub credentials: HashMap<CredentialId, CredentialId>,
    pub hosts: HashMap<HostId, HostId>,
    pub networks: HashMap<NetworkId, NetworkId>,
}

impl ImportMaps {
    /// Rewrites `s` like the import rewrites a folder's or host's settings
    /// in workspace `ws`: references follow the maps (or inherit again when
    /// their target was not imported), an own credential gets a new id, and
    /// forwards do not start on their own.
    pub fn remap_settings(&self, s: &mut HostSettings, ws: crate::ids::WorkspaceId) {
        s.start_tunnels = false;
        s.serial_auto_open = false;
        if let Inheritable::Value(Some(id)) = s.jump_host {
            s.jump_host = match self.hosts.get(&id) {
                Some(n) => Inheritable::Value(Some(*n)),
                None => Inheritable::Inherit,
            };
        }
        if let Inheritable::Value(Some(id)) = s.network {
            s.network = match self.networks.get(&id) {
                Some(n) => Inheritable::Value(Some(*n)),
                None => Inheritable::Inherit,
            };
        }
        match &mut s.credential {
            CredentialChoice::Saved(id) => {
                s.credential = match self.credentials.get(id) {
                    Some(n) => CredentialChoice::Saved(*n),
                    None => CredentialChoice::Inherit,
                }
            }
            CredentialChoice::Own(c) => {
                c.id = CredentialId::new();
                c.workspace = ws;
            }
            CredentialChoice::Inherit => {}
        }
    }
}

/// What an import writes, worked out against `existing` (workspace
/// `ws`'s records) without saving anything: the app saves it to its store
/// ([`apply_import_mapped`]), the web page as changes that sync.
#[derive(Clone, Debug, Default)]
pub struct ImportPlan {
    pub preview: ImportPreview,
    pub maps: ImportMaps,
    /// In the order to save them.
    pub networks: Vec<Network>,
    pub folders: Vec<Folder>,
    pub credentials: Vec<Credential>,
    pub hosts: Vec<Host>,
    pub snippets: Vec<Snippet>,
    pub scripts: Vec<crate::scripts::Script>,
    pub known_hosts: Vec<KnownHostEntry>,
}

/// The records [`apply_import_mapped`] saves, and where they went.
pub fn plan_import(
    bundle: ExportBundle,
    existing: &WorkspaceSnapshot,
    ws: crate::ids::WorkspaceId,
    target_folder: Option<FolderId>,
    policy: ConflictPolicy,
    trust_host_keys: bool,
) -> Result<ImportPlan, ExportError> {
    // Bundles from a file were checked when read; one handed over another
    // way (a backup) is checked here too.
    if bundle.format > FORMAT_VERSION {
        return Err(ExportError::NewerFormat {
            found: bundle.format,
            supported: FORMAT_VERSION,
        });
    }
    let preview = preview_import(&bundle, existing);
    let mut plan = ImportPlan::default();
    let conflict_of: HashMap<HostId, HostId> = preview.conflicts.iter().copied().collect();
    // Where each imported host ends up: the host it replaces or is skipped
    // for, else a new one. "Connect through" settings follow this map.
    let host_map: HashMap<HostId, HostId> = bundle
        .hosts
        .iter()
        .map(|h| {
            let id = match (conflict_of.get(&h.id), policy) {
                (Some(ex), ConflictPolicy::Skip | ConflictPolicy::Replace) => *ex,
                _ => HostId::new(),
            };
            (h.id, id)
        })
        .collect();
    let existing_hosts: HashSet<HostId> = existing.hosts.iter().map(|h| h.id).collect();

    let cred_map: HashMap<CredentialId, CredentialId> = bundle
        .credentials
        .iter()
        .map(|c| (c.id, CredentialId::new()))
        .collect();
    let folder_map: HashMap<FolderId, FolderId> = bundle
        .folders
        .iter()
        .map(|f| (f.id, FolderId::new()))
        .collect();
    // A network already here is used as it is; the rest are added.
    let network_map: HashMap<NetworkId, NetworkId> = bundle
        .networks
        .iter()
        .map(|n| {
            let id = existing
                .networks
                .iter()
                .find(|e| same_network(e, n))
                .map_or_else(NetworkId::new, |e| e.id);
            (n.id, id)
        })
        .collect();
    let existing_networks: HashSet<NetworkId> = existing.networks.iter().map(|n| n.id).collect();

    let fix_credential = |s: &mut HostSettings| match &mut s.credential {
        CredentialChoice::Saved(id) => {
            s.credential = match cred_map.get(id) {
                Some(n) => CredentialChoice::Saved(*n),
                None => CredentialChoice::Inherit,
            }
        }
        CredentialChoice::Own(c) => {
            c.id = CredentialId::new();
            c.workspace = ws;
        }
        CredentialChoice::Inherit => {}
    };
    // A jump host that is neither in the file nor already here is dropped
    // (the host inherits again), like a credential that is not there.
    let fix_jump = |s: &mut HostSettings| {
        if let Inheritable::Value(Some(id)) = s.jump_host {
            s.jump_host = match host_map.get(&id) {
                Some(n) => Inheritable::Value(Some(*n)),
                None if existing_hosts.contains(&id) => Inheritable::Value(Some(id)),
                None => Inheritable::Inherit,
            };
        }
    };
    // Likewise a network.
    let fix_network = |s: &mut HostSettings| {
        if let Inheritable::Value(Some(id)) = s.network {
            s.network = match network_map.get(&id) {
                Some(n) => Inheritable::Value(Some(*n)),
                None if existing_networks.contains(&id) => Inheritable::Value(Some(id)),
                None => Inheritable::Inherit,
            };
        }
    };
    let fix_settings = |s: &mut HostSettings| {
        // Importing never starts forwards.
        s.start_tunnels = false;
        s.serial_auto_open = false;
        fix_jump(s);
        fix_network(s);
        fix_credential(s)
    };

    for n in &bundle.networks {
        let id = network_map[&n.id];
        if existing_networks.contains(&id) {
            continue;
        }
        let mut n = n.clone();
        n.id = id;
        n.workspace = ws;
        plan.networks.push(n);
    }

    // Existing children of the target folder: new top-level items go after them.
    let mut last_folder_key: Option<OrderKey> = existing
        .folders
        .iter()
        .filter(|f| f.parent == target_folder)
        .map(|f| f.order_key.clone())
        .max();
    let mut last_host_key: Option<OrderKey> = existing
        .hosts
        .iter()
        .filter(|h| h.folder == target_folder)
        .map(|h| h.order_key.clone())
        .max();

    let mut folders = bundle.folders;
    folders.sort_by(|a, b| a.order_key.cmp(&b.order_key));
    for mut f in folders {
        let old = f.id;
        f.id = folder_map[&old];
        f.workspace = ws;
        f.parent = match f.parent.and_then(|p| folder_map.get(&p)) {
            Some(n) => Some(*n),
            None => {
                let k = OrderKey::between(last_folder_key.as_ref(), None);
                last_folder_key = Some(k.clone());
                f.order_key = k;
                target_folder
            }
        };
        fix_settings(&mut f.defaults);
        plan.folders.push(f);
    }

    for c in &bundle.credentials {
        let mut c = c.clone();
        c.id = cred_map[&c.id];
        c.workspace = ws;
        plan.credentials.push(c);
    }

    let stripped: HashSet<CredentialId> = bundle.needs_secret.iter().copied().collect();
    let mut hosts = bundle.hosts;
    hosts.sort_by(|a, b| a.order_key.cmp(&b.order_key));
    for mut h in hosts {
        if h.protocol == Protocol::Unknown {
            continue;
        }
        let old = h.id;
        let conflict = conflict_of.get(&old).copied();
        if conflict.is_some() && policy == ConflictPolicy::Skip {
            continue;
        }
        // Credential data stripped by a plain export must not wipe a working one.
        let stripped_cred = match &h.settings.credential {
            CredentialChoice::Own(c) => stripped.contains(&c.id),
            CredentialChoice::Saved(id) => stripped.contains(id),
            CredentialChoice::Inherit => false,
        };
        h.id = host_map[&old];
        h.workspace = ws;
        fix_settings(&mut h.settings);
        let top_level = match h.folder.and_then(|p| folder_map.get(&p)) {
            Some(n) => {
                h.folder = Some(*n);
                false
            }
            None => {
                h.folder = target_folder;
                true
            }
        };
        match (conflict, policy) {
            (Some(ex), ConflictPolicy::Replace) => {
                let ex = existing
                    .hosts
                    .iter()
                    .find(|e| e.id == ex)
                    .expect("conflict refers to an existing host");
                h.id = ex.id;
                h.folder = ex.folder;
                h.order_key = ex.order_key.clone();
                if stripped_cred {
                    h.settings.credential = ex.settings.credential.clone();
                }
            }
            (Some(_), _) => {
                h.name.push_str(" (imported)");
                if top_level {
                    let k = OrderKey::between(last_host_key.as_ref(), None);
                    last_host_key = Some(k.clone());
                    h.order_key = k;
                }
            }
            (None, _) => {
                if top_level {
                    let k = OrderKey::between(last_host_key.as_ref(), None);
                    last_host_key = Some(k.clone());
                    h.order_key = k;
                }
            }
        }
        plan.hosts.push(h);
    }

    let mut last_snippet_key: Option<OrderKey> =
        existing.snippets.iter().map(|s| s.order_key.clone()).max();
    let mut snippets = bundle.snippets;
    snippets.sort_by(|a, b| a.order_key.cmp(&b.order_key));
    for mut s in snippets {
        if existing.snippets.iter().any(|e| same_snippet(e, &s)) {
            continue;
        }
        s.id = SnippetId::new();
        s.workspace = ws;
        let k = OrderKey::between(last_snippet_key.as_ref(), None);
        last_snippet_key = Some(k.clone());
        s.order_key = k;
        plan.snippets.push(s);
    }
    for mut s in bundle.scripts {
        if existing.scripts.iter().any(|e| same_script(e, &s)) {
            continue;
        }
        s.id = crate::ids::ScriptId::new();
        s.workspace = ws;
        plan.scripts.push(s);
    }

    // Never overwrite an existing pin, and add none for a host that
    // already has one: only keys for hosts with no pin are added.
    if trust_host_keys {
        plan.known_hosts = classify_pins(&bundle.known_hosts, &existing.known_hosts)
            .0
            .into_iter()
            .cloned()
            .collect();
    }
    plan.preview = preview;
    plan.maps = ImportMaps {
        credentials: cred_map,
        hosts: host_map,
        networks: network_map,
    };
    Ok(plan)
}

/// [`apply_import`], also returning where the records went.
#[cfg(feature = "sqlite")]
pub fn apply_import_mapped(
    bundle: ExportBundle,
    repo: &WorkspaceRepo,
    target_folder: Option<FolderId>,
    policy: ConflictPolicy,
    trust_host_keys: bool,
) -> Result<(ImportPreview, ImportMaps), ExportError> {
    let existing = repo.snapshot()?;
    let plan = plan_import(
        bundle,
        &existing,
        repo.workspace,
        target_folder,
        policy,
        trust_host_keys,
    )?;
    for n in &plan.networks {
        repo.save_network(n)?;
    }
    for f in &plan.folders {
        repo.save_folder(f)?;
    }
    for c in &plan.credentials {
        repo.save_credential(c)?;
    }
    for h in &plan.hosts {
        repo.save_host(h)?;
    }
    for s in &plan.snippets {
        repo.save_snippet(s)?;
    }
    for s in &plan.scripts {
        repo.save_script(s)?;
    }
    for k in &plan.known_hosts {
        repo.save_known_host(k)?;
    }
    Ok((plan.preview, plan.maps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_export_drops_the_sudo_password() {
        let mut s = HostSettings::default();
        s.about.sudo_password = Some(Secret::from("hunter2"));
        s.about.tags = vec!["prod".into()];
        let mut needs = Vec::new();
        strip_settings(&mut s, &mut needs);
        assert_eq!(s.about.sudo_password, None);
        assert_eq!(s.about.tags, ["prod"]);
        assert!(needs.is_empty());
    }
}
