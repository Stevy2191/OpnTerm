// SPDX-License-Identifier: GPL-3.0-or-later
//! The decrypted vault as the page shows it: workspaces, the folder tree,
//! search, host details and what can be copied. Changes made here and not
//! synced yet show as they will be (`crate::edit`).

use crate::cache::ItemCache;
use opnterm_core::about::{RowLook, host_matches, parent_of_host};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{ResolvedCredential, folder_chain, resolve, source_label};
use opnterm_core::main_layout::{CardHas, DRAWER, HostAction, card_actions};
use opnterm_core::model::{
    Credential, CredentialKind, Folder, Host, HostSettings, Protocol, Snippet, SortMode, Workspace,
    WorkspaceKind,
};
use opnterm_core::network::Network;
use opnterm_core::order::{NodeRef, natural_cmp, sorted_children};
use opnterm_core::repo::{KnownHostEntry, WorkspaceInfo, WorkspaceSnapshot};
use opnterm_core::store::RecordKind;
use opnterm_sync::SyncError;
use opnterm_vault::UnlockedVault;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Debug, Default)]
pub struct WorkspaceView {
    pub workspace: Option<Workspace>,
    pub folders: Vec<Folder>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub known_hosts: Vec<KnownHostEntry>,
    pub snippets: Vec<Snippet>,
    /// WireGuard networks. The web client does not use them (the server
    /// makes its sessions), but keeps them for the host settings that
    /// point at them.
    pub networks: Vec<Network>,
    /// The script library (#18), by name.
    pub scripts: Vec<opnterm_core::scripts::Script>,
    /// Backup destinations (#21), by name.
    pub destinations: Vec<opnterm_core::destinations::Destination>,
}

impl WorkspaceView {
    pub fn id(&self) -> WorkspaceId {
        self.ws().id
    }

    pub fn name(&self) -> &str {
        &self.ws().name
    }

    pub fn workspace_ref(&self) -> &Workspace {
        self.ws()
    }

    fn ws(&self) -> &Workspace {
        self.workspace
            .as_ref()
            .expect("a view always has its workspace")
    }

    pub fn host(&self, id: HostId) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// The parts the shared helpers (`opnterm_core::credentials`, forms)
    /// take.
    pub fn snapshot(&self) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            folders: self.folders.clone(),
            hosts: self.hosts.clone(),
            credentials: self.credentials.clone(),
            known_hosts: self.known_hosts.clone(),
            snippets: self.snippets.clone(),
            networks: self.networks.clone(),
            scripts: self.scripts.clone(),
            destinations: self.destinations.clone(),
        }
    }
}

impl WorkspaceView {
    /// The workspace's records, for comparing hosts across workspaces.
    pub fn space(&self) -> Option<opnterm_core::same_machine::Space<'_>> {
        Some(opnterm_core::same_machine::Space {
            workspace: self.workspace.as_ref()?,
            folders: &self.folders,
            hosts: &self.hosts,
            credentials: &self.credentials,
        })
    }
}

/// The hosts of the other workspaces that are the same machine as `host`
/// (#89), which may be a draft not saved yet in workspace `own`.
pub fn same_machine_elsewhere(
    v: &VaultView,
    own: WorkspaceId,
    host: &Host,
) -> Vec<opnterm_core::same_machine::Elsewhere> {
    let Some(mine) = v.workspace(own).and_then(WorkspaceView::space) else {
        return Vec::new();
    };
    let key = opnterm_core::same_machine::machine_key(&mine, host);
    let spaces: Vec<_> = v
        .workspaces
        .iter()
        .filter_map(WorkspaceView::space)
        .collect();
    opnterm_core::same_machine::find_elsewhere(&spaces, own, &key)
}

/// Every workspace the account's items describe.
#[derive(Clone, Debug, Default)]
pub struct VaultView {
    pub workspaces: Vec<WorkspaceView>,
    /// Items that did not decrypt or did not parse.
    pub unreadable: usize,
    /// Items written by a newer OpnTerm (shown once this one is updated).
    pub newer: usize,
    /// Changes made here that the server has not taken yet.
    pub pending: usize,
    /// Conflict notices, newest first.
    pub notices: Vec<crate::edit::Notice>,
    /// The account's synced look (#112), if a device saved one.
    pub look: Option<opnterm_core::look::Look>,
    /// The account's imported skins (their text files).
    pub skins: Vec<opnterm_core::look::SyncedSkin>,
}

#[derive(Default)]
struct Parts {
    name: Option<String>,
    info_deleted: bool,
    defaults: Option<HostSettings>,
    folders: Vec<Folder>,
    hosts: Vec<Host>,
    credentials: Vec<Credential>,
    known_hosts: Vec<KnownHostEntry>,
    snippets: Vec<Snippet>,
    networks: Vec<Network>,
    scripts: Vec<opnterm_core::scripts::Script>,
    destinations: Vec<opnterm_core::destinations::Destination>,
    live: usize,
}

fn parse<T: DeserializeOwned>(v: Value, unreadable: &mut usize) -> Option<T> {
    match serde_json::from_value(v) {
        Ok(t) => Some(t),
        Err(_) => {
            *unreadable += 1;
            None
        }
    }
}

impl VaultView {
    /// Opens every cached item with the vault key. `server_url` is what the
    /// workspaces are on (this page's own origin).
    pub fn decrypt(vault: &UnlockedVault, cache: &ItemCache, server_url: &str) -> VaultView {
        let mut out = VaultView::default();
        let mut parts: BTreeMap<Uuid, Parts> = BTreeMap::new();
        let keys: HashMap<_, _> = cache.workspace_keys(vault).into_iter().collect();
        let ids: std::collections::BTreeSet<&Uuid> =
            cache.items.keys().chain(cache.pending.keys()).collect();
        for id in ids {
            let item = cache.current(id).expect("listed above");
            let ws = WorkspaceId(item.workspace.unwrap_or_default());
            let opened = opnterm_sync::open_kept(
                vault,
                keys.get(&ws),
                ws,
                *id,
                item.version,
                &item.ciphertext.0,
            );
            let env = match opened {
                Ok(e) => e,
                Err(SyncError::NewerFormat { .. }) => {
                    out.newer += 1;
                    continue;
                }
                Err(_) => {
                    out.unreadable += 1;
                    continue;
                }
            };
            let p = parts.entry(env.workspace).or_default();
            let Some(kind) = RecordKind::parse(&env.kind) else {
                continue;
            };
            let Some(payload) = env.payload else {
                if kind == RecordKind::WorkspaceInfo {
                    p.info_deleted = true;
                }
                continue;
            };
            let u = &mut out.unreadable;
            match kind {
                RecordKind::WorkspaceInfo => {
                    p.name = parse::<WorkspaceInfo>(payload, u).map(|i| i.name);
                }
                RecordKind::WorkspaceDefaults => p.defaults = parse(payload, u),
                RecordKind::Folder => p.folders.extend(parse(payload, u)),
                RecordKind::Host => p.hosts.extend(parse(payload, u)),
                RecordKind::Credential => p.credentials.extend(parse(payload, u)),
                RecordKind::KnownHost => p.known_hosts.extend(parse(payload, u)),
                RecordKind::Snippet => p.snippets.extend(parse(payload, u)),
                RecordKind::Script => p.scripts.extend(parse(payload, u)),
                RecordKind::Destination => p.destinations.extend(parse(payload, u)),
                RecordKind::Network => p.networks.extend(parse(payload, u)),
                // The account's look and skins (#112): not a workspace.
                RecordKind::Look => {
                    out.look = parse(payload, u);
                    continue;
                }
                RecordKind::Skin => {
                    out.skins.extend(parse(payload, u));
                    continue;
                }
                // Only for opening the workspace's items.
                RecordKind::WorkspaceKey => continue,
                // These never sync.
                RecordKind::ServerSession | RecordKind::SyncConflict | RecordKind::NetworkKey => {
                    continue;
                }
            }
            p.live += 1;
        }
        for (id, p) in parts {
            if p.info_deleted || p.live == 0 {
                continue;
            }
            let ws = WorkspaceId(id);
            // A record must belong to the workspace it was filed under.
            let mut v = WorkspaceView {
                workspace: Some(Workspace {
                    id: ws,
                    name: p.name.unwrap_or_else(|| "Workspace".into()),
                    kind: WorkspaceKind::Server {
                        url: server_url.to_string(),
                    },
                    defaults: p.defaults.unwrap_or_default(),
                }),
                folders: p.folders,
                hosts: p.hosts,
                credentials: p.credentials,
                known_hosts: p.known_hosts,
                snippets: p.snippets,
                networks: p.networks,
                scripts: p.scripts,
                destinations: p.destinations,
            };
            v.folders.retain(|f| f.workspace == ws);
            v.hosts.retain(|h| h.workspace == ws);
            v.credentials.retain(|c| c.workspace == ws);
            v.snippets.retain(|c| c.workspace == ws);
            v.scripts.retain(|c| c.workspace == ws);
            v.scripts
                .sort_by(|a, b| opnterm_core::order::natural_cmp(&a.name, &b.name));
            v.destinations.retain(|d| d.workspace == ws);
            v.destinations
                .sort_by(|a, b| opnterm_core::order::natural_cmp(&a.name, &b.name));
            v.networks.retain(|n| n.workspace == ws);
            v.networks
                .sort_by(|a, b| natural_cmp(&a.name, &b.name).then(a.id.0.cmp(&b.id.0)));
            v.snippets
                .sort_by(|a, b| a.order_key.cmp(&b.order_key).then(a.id.0.cmp(&b.id.0)));
            v.credentials
                .sort_by(|a, b| natural_cmp(&a.name, &b.name).then(a.id.0.cmp(&b.id.0)));
            out.workspaces.push(v);
        }
        out.pending = cache.pending.len();
        out.notices = crate::edit::notices(vault, cache);
        out.workspaces
            .sort_by(|a, b| natural_cmp(a.name(), b.name()).then(a.id().0.cmp(&b.id().0)));
        out
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&WorkspaceView> {
        self.workspaces.iter().find(|w| w.id() == id)
    }
}

/// One line of the host list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Folder {
        id: FolderId,
        depth: u8,
        name: String,
        expanded: bool,
        /// How its contents are ordered: "Custom" or "A\u{2013}Z", as in the
        /// apps' sidebar.
        sort: &'static str,
        /// Its colour and icon (#103).
        look: RowLook,
    },
    Host {
        id: HostId,
        depth: u8,
        name: String,
        address: String,
        protocol: &'static str,
        /// Set to server sessions (here or by a folder): "Server".
        badge: Option<&'static str>,
        /// Its colour, icon and tags (#103).
        look: RowLook,
        /// Listed under another host, one level deeper.
        nested: bool,
    },
}

/// A folder's order as the apps' sidebar names it.
pub fn sort_label(m: SortMode) -> &'static str {
    match m {
        SortMode::Custom => "Custom",
        SortMode::Alphabetical => "A\u{2013}Z",
    }
}

pub fn protocol_label(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Serial => "Serial",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
    }
}

/// Marks `start` and its ancestors; bounded, so a parent cycle cannot hang.
fn mark_chain(folders: &[Folder], start: Option<FolderId>, out: &mut HashSet<FolderId>) {
    let mut cur = start;
    for _ in 0..=folders.len() {
        let Some(id) = cur else { break };
        out.insert(id);
        cur = folders.iter().find(|f| f.id == id).and_then(|f| f.parent);
    }
}

/// The host list of `ws`, the way the desktop sidebar orders it. With a
/// filter, only matching hosts (by name or address) and folders (by name)
/// show, with their folders opened.
pub fn rows(ws: &WorkspaceView, filter: &str, expanded: &HashSet<FolderId>) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let filter = (!needle.is_empty()).then_some(needle.as_str());
    let visible = filter.map(|n| {
        let mut set = HashSet::new();
        for h in ws.hosts.iter().filter(|h| host_matches(h, n)) {
            mark_chain(&ws.folders, h.folder, &mut set);
            // Shown under its parent hosts (#103): their folders too.
            let mut cur = parent_of_host(h, &ws.hosts);
            for _ in 0..64 {
                let Some(p) = cur.and_then(|p| ws.hosts.iter().find(|x| x.id == p)) else {
                    break;
                };
                mark_chain(&ws.folders, p.folder, &mut set);
                cur = parent_of_host(p, &ws.hosts);
            }
        }
        for f in ws
            .folders
            .iter()
            .filter(|f| f.name.to_lowercase().contains(n))
        {
            mark_chain(&ws.folders, Some(f.id), &mut set);
        }
        set
    });
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    emit(
        ws,
        None,
        SortMode::Custom,
        0,
        filter,
        visible.as_ref(),
        expanded,
        &mut seen,
        &mut out,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn emit(
    ws: &WorkspaceView,
    parent: Option<FolderId>,
    mode: SortMode,
    depth: u8,
    filter: Option<&str>,
    visible: Option<&HashSet<FolderId>>,
    expanded: &HashSet<FolderId>,
    seen: &mut HashSet<FolderId>,
    out: &mut Vec<Row>,
) {
    for node in sorted_children(&ws.folders, &ws.hosts, parent, mode) {
        match node {
            NodeRef::Folder(fid) => {
                if !seen.insert(fid) || visible.is_some_and(|v| !v.contains(&fid)) {
                    continue;
                }
                let Some(f) = ws.folders.iter().find(|f| f.id == fid) else {
                    continue;
                };
                let open = filter.is_some() || expanded.contains(&fid);
                out.push(Row::Folder {
                    id: fid,
                    depth,
                    name: f.name.clone(),
                    expanded: open,
                    sort: sort_label(f.sort_mode),
                    look: RowLook {
                        tags: Vec::new(),
                        ..RowLook::of(&f.defaults.about)
                    },
                });
                if open {
                    let d = depth.saturating_add(1);
                    emit(
                        ws,
                        Some(fid),
                        f.sort_mode,
                        d,
                        filter,
                        visible,
                        expanded,
                        seen,
                        out,
                    );
                }
            }
            NodeRef::Host(hid) => {
                let Some(h) = ws.host(hid) else { continue };
                // Listed under its parent host instead (#103).
                if nested_under(ws, h, filter).is_some() {
                    continue;
                }
                emit_host(ws, h, depth, false, filter, out);
            }
        }
    }
}

/// The host `h` shows under: its parent, when the parent shows too.
fn nested_under(ws: &WorkspaceView, h: &Host, filter: Option<&str>) -> Option<HostId> {
    let p = parent_of_host(h, &ws.hosts)?;
    let parent = ws.host(p)?;
    match filter {
        Some(n) if !shows_host(ws, parent, n) => None,
        _ => Some(p),
    }
}

/// Whether `h` shows with filter `n`: it matches, or a host under it does.
fn shows_host(ws: &WorkspaceView, h: &Host, n: &str) -> bool {
    host_matches(h, n)
        || ws
            .hosts
            .iter()
            .any(|c| parent_of_host(c, &ws.hosts) == Some(h.id) && shows_host(ws, c, n))
}

/// Host `h`'s row, then the hosts listed under it.
fn emit_host(
    ws: &WorkspaceView,
    h: &Host,
    depth: u8,
    nested: bool,
    filter: Option<&str>,
    out: &mut Vec<Row>,
) {
    if filter.is_some_and(|n| !shows_host(ws, h, n))
        || out
            .iter()
            .any(|r| matches!(r, Row::Host { id, .. } if *id == h.id))
    {
        return;
    }
    let chain = folder_chain(&ws.folders, h.folder);
    let badge = resolve(h, &chain, ws.ws(), &ws.credentials)
        .server_sessions
        .value
        .badge();
    out.push(Row::Host {
        id: h.id,
        depth,
        name: h.name.clone(),
        address: h.address.clone(),
        protocol: protocol_label(h.protocol),
        badge,
        look: RowLook::of(&h.settings.about),
        nested,
    });
    let mut children: Vec<&Host> = ws
        .hosts
        .iter()
        .filter(|c| nested_under(ws, c, filter) == Some(h.id))
        .collect();
    children.sort_by(|a, b| a.order_key.cmp(&b.order_key));
    for c in children {
        emit_host(ws, c, depth.saturating_add(1), true, filter, out);
    }
}

/// What the details pane shows for a host. No secrets: those are fetched
/// with [`copy_text`] only when a copy button is pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDetails {
    pub name: String,
    pub protocol: &'static str,
    pub address: String,
    pub port: Option<u16>,
    /// "Servers / Web", empty at the top level.
    pub folder_path: String,
    pub username: Option<String>,
    /// How it signs in, in words.
    pub sign_in: String,
    /// Where that comes from: "Set on this host", "From folder “Lab”"...
    pub sign_in_from: String,
    pub has_password: bool,
    pub has_key: bool,
    pub jump_host: Option<String>,
    /// "ssh-ed25519 SHA256:…" for each trusted host key.
    pub host_keys: Vec<String>,
    /// SSH or Telnet: the browser can open a terminal to it.
    pub connectable: bool,
    /// SSH: the browser can open its files (SFTP).
    pub has_files: bool,
    /// SSH with the Services feature on (#107).
    pub has_services: bool,
    /// SSH with the Docker feature on (#106).
    pub has_docker: bool,
}

fn credential_of(ws: &WorkspaceView, host: &Host) -> (ResolvedCredential, Option<String>) {
    let (c, _, jump) = credential_from(ws, host);
    (c, jump)
}

fn credential_from(
    ws: &WorkspaceView,
    host: &Host,
) -> (ResolvedCredential, String, Option<String>) {
    let chain = folder_chain(&ws.folders, host.folder);
    let eff = resolve(host, &chain, ws.ws(), &ws.credentials);
    let jump = eff
        .jump_host
        .value
        .and_then(|id| ws.host(id))
        .map(|h| h.name.clone());
    let from = source_label(&eff.credential.source, &ws.folders);
    (eff.credential.value, from, jump)
}

fn resolved(c: &ResolvedCredential) -> Option<&Credential> {
    match c {
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => Some(c),
        _ => None,
    }
}

pub fn host_details(ws: &WorkspaceView, id: HostId) -> Option<HostDetails> {
    let host = ws.host(id)?;
    let (cred, sign_in_from, jump_host) = credential_from(ws, host);
    let c = resolved(&cred);
    let username = c
        .map(|c| match &c.domain {
            Some(d) if !d.is_empty() => format!("{d}\\{}", c.username),
            _ => c.username.clone(),
        })
        .filter(|u| !u.is_empty());
    let (has_password, has_key) = match c.map(|c| &c.kind) {
        Some(CredentialKind::VaultPassword { password }) => (!password.expose().is_empty(), false),
        Some(CredentialKind::VaultKey { private_key, .. }) => {
            (false, !private_key.expose().trim().is_empty())
        }
        _ => (false, false),
    };
    let how = match c.map(|c| &c.kind) {
        Some(CredentialKind::VaultPassword { .. }) if has_password => "a saved password",
        Some(CredentialKind::VaultKey { .. }) if has_key => "a saved key",
        Some(CredentialKind::VaultPassword { .. } | CredentialKind::VaultKey { .. }) => {
            "a credential whose secret is not saved"
        }
        Some(CredentialKind::Agent { .. }) => "the SSH agent (not from a web page)",
        Some(CredentialKind::AskEveryTime) | None => "asks every time",
    };
    let sign_in = match &cred {
        ResolvedCredential::Saved(c) => format!("{how} (\u{201c}{}\u{201d})", c.name),
        ResolvedCredential::MissingSaved(_) => "a saved credential that was deleted".into(),
        _ => how.to_string(),
    };
    let chain = folder_chain(&ws.folders, host.folder);
    let folder_path = chain
        .iter()
        .rev()
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    let port = host.effective_port();
    let host_keys = ws
        .known_hosts
        .iter()
        .filter(|k| k.host.eq_ignore_ascii_case(&host.address) && Some(k.port) == port)
        .map(|k| format!("{} {}", k.algorithm, k.fingerprint_sha256))
        .collect();
    Some(HostDetails {
        name: host.name.clone(),
        protocol: protocol_label(host.protocol),
        address: host.address.clone(),
        port,
        folder_path,
        username,
        sign_in,
        sign_in_from,
        has_password,
        has_key,
        jump_host,
        host_keys,
        connectable: matches!(host.protocol, Protocol::Ssh | Protocol::Telnet),
        has_files: host.protocol == Protocol::Ssh,
        has_services: host.protocol == Protocol::Ssh
            && host.settings.about.features.services == Some(true),
        has_docker: host.protocol == Protocol::Ssh
            && host.settings.about.features.docker == Some(true),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyWhat {
    Address,
    Username,
    Password,
    PrivateKey,
}

/// The text a copy button puts on the clipboard, if the host has it.
pub fn copy_text(ws: &WorkspaceView, id: HostId, what: CopyWhat) -> Option<Zeroizing<String>> {
    let host = ws.host(id)?;
    if what == CopyWhat::Address {
        return Some(Zeroizing::new(host.address.clone()));
    }
    let (cred, _) = credential_of(ws, host);
    let c = resolved(&cred)?;
    let text = match (what, &c.kind) {
        (CopyWhat::Username, _) => c.username.clone(),
        (CopyWhat::Password, CredentialKind::VaultPassword { password }) => {
            password.expose().to_string()
        }
        (CopyWhat::PrivateKey, CredentialKind::VaultKey { private_key, .. }) => {
            private_key.expose().to_string()
        }
        _ => return None,
    };
    (!text.is_empty()).then(|| Zeroizing::new(text))
}

/// The drawer's workspace choice (#99) as kept in the browser: a
/// workspace's id ("all" from an older version).
pub fn drawer_key(choice: Option<WorkspaceId>) -> String {
    choice.map_or_else(|| "all".into(), |w| w.0.to_string())
}

/// The drawer's workspace from what the browser kept: `None` for nothing
/// kept, "all" (an older version's choice), or a workspace that is gone;
/// the caller then falls back to the first workspace.
pub fn drawer_choice(saved: Option<&str>, workspaces: &[WorkspaceId]) -> Option<WorkspaceId> {
    let id = Uuid::parse_str(saved?.trim()).ok().map(WorkspaceId)?;
    workspaces.contains(&id).then_some(id)
}

/// Whether workspace `ws` is listed in the sidebar: always on a wide
/// screen; on a phone, the chosen one (or all), except while searching,
/// which looks across every workspace.
pub fn drawer_shows(
    ws: WorkspaceId,
    choice: Option<WorkspaceId>,
    phone: bool,
    filter: &str,
) -> bool {
    !phone || !filter.trim().is_empty() || choice.is_none_or(|c| c == ws)
}

/// The buttons a host's card in the drawer shows on this page: the apps'
/// ([`card_actions`](opnterm_core::main_layout::card_actions)), less what a
/// browser can't do. Tunnels never (a page can't listen on ports); with
/// browser terminals off (`terminals`), none that open a session.
/// `monitored`: the server checks the host (it has metrics).
pub fn card_buttons(
    protocol: Protocol,
    features: &opnterm_core::about::Features,
    monitored: bool,
    terminals: bool,
) -> Vec<HostAction> {
    let has = CardHas {
        forwards: false,
        tunnel_running: false,
        metrics: monitored,
    };
    card_actions(protocol, features, has)
        .into_iter()
        .filter(|a| match a {
            HostAction::Tunnels => false,
            // Serial needs the apps.
            HostAction::Terminal => terminals && protocol != Protocol::Serial,
            HostAction::Files | HostAction::Tmux | HostAction::Docker | HostAction::Services => {
                terminals
            }
            HostAction::Metrics | HostAction::More => true,
        })
        .collect()
}

/// The tools a host tab's strip shows on this page: the card's buttons
/// ([`card_buttons`]) as tools, in the strip's order (no More; no Tunnels,
/// which a page can't listen for).
pub fn tool_strip(
    protocol: Protocol,
    features: &opnterm_core::about::Features,
    monitored: bool,
    terminals: bool,
) -> Vec<opnterm_core::main_layout::ToolKind> {
    card_buttons(protocol, features, monitored, terminals)
        .into_iter()
        .filter_map(opnterm_core::main_layout::ToolKind::of_action)
        .collect()
}

/// A host card's button and the gap after it, and the drawer's padding
/// and a card's (each side), in px (`static/style.css`).
const CARD_BUTTON: f32 = 24.0;
const CARD_BUTTON_GAP: f32 = 4.0;
const DRAWER_PAD: f32 = 8.0;
const CARD_PAD: f32 = 10.0;
/// A card's indent per folder level, in px.
pub const CARD_INDENT: f32 = 12.0;

/// How many buttons fit on a card `depth` folders deep in the drawer (for
/// [`fit_actions`](opnterm_core::main_layout::fit_actions)).
pub fn card_button_room(depth: u8) -> usize {
    let inner = DRAWER - 2.0 * (DRAWER_PAD + CARD_PAD) - 2.0 - CARD_INDENT * f32::from(depth);
    ((inner + CARD_BUTTON_GAP) / (CARD_BUTTON + CARD_BUTTON_GAP)).max(0.0) as usize
}

#[cfg(test)]
mod card_tests {
    use super::*;
    use opnterm_core::about::Features;

    #[test]
    fn cards_show_what_works_in_a_browser() {
        let on = Features {
            docker: Some(true),
            services: Some(true),
            tunnels: Some(true),
            ..Features::default()
        };
        let all = card_buttons(Protocol::Ssh, &on, true, true);
        assert_eq!(
            all,
            vec![
                HostAction::Terminal,
                HostAction::Files,
                HostAction::Tmux,
                HostAction::Metrics,
                HostAction::Docker,
                HostAction::Services,
                HostAction::More,
            ]
        );
        // Telnet: a terminal and More, never Files.
        assert_eq!(
            card_buttons(Protocol::Telnet, &Features::default(), false, true),
            vec![HostAction::Terminal, HostAction::More]
        );
        // RDP and VNC open in the apps: More only.
        assert_eq!(
            card_buttons(Protocol::Rdp, &Features::default(), false, true),
            vec![HostAction::More]
        );
        // Browser terminals off: nothing that opens a session.
        assert_eq!(
            card_buttons(Protocol::Ssh, &on, true, false),
            vec![HostAction::Metrics, HostAction::More]
        );
    }

    #[test]
    fn every_button_fits_at_the_top_and_fewer_deeper_down() {
        assert!(card_button_room(0) >= HostAction::ORDER.len());
        assert!(card_button_room(4) < card_button_room(0));
        assert_eq!(card_button_room(40), 0);
    }
}

#[cfg(test)]
mod same_machine_tests {
    use super::*;
    use opnterm_core::model::{HostSettings, Protocol, WorkspaceKind};
    use opnterm_core::order::OrderKey;

    fn ws(name: &str, hosts: &[(&str, &str)]) -> WorkspaceView {
        let id = WorkspaceId::new();
        WorkspaceView {
            workspace: Some(Workspace {
                id,
                name: name.into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings::default(),
            }),
            hosts: hosts
                .iter()
                .map(|(n, a)| Host {
                    id: HostId::new(),
                    workspace: id,
                    folder: None,
                    name: (*n).into(),
                    protocol: Protocol::Ssh,
                    address: (*a).into(),
                    port: None,
                    order_key: OrderKey::first(),
                    settings: HostSettings::default(),
                })
                .collect(),
            ..WorkspaceView::default()
        }
    }

    #[test]
    fn a_new_host_is_matched_in_the_other_workspaces() {
        let home = ws("Home", &[("nas", "nas.lan")]);
        let local = ws("Local", &[]);
        let draft = Host {
            workspace: local.id(),
            ..local_host(&local, "nas.LAN")
        };
        let v = VaultView {
            workspaces: vec![home.clone(), local.clone()],
            ..VaultView::default()
        };
        let found = same_machine_elsewhere(&v, local.id(), &draft);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].host, home.hosts[0].id);
        assert!(
            same_machine_elsewhere(&v, local.id(), &local_host(&local, "other.lan")).is_empty()
        );
    }

    fn local_host(w: &WorkspaceView, address: &str) -> Host {
        Host {
            id: HostId::new(),
            workspace: w.id(),
            folder: None,
            name: "draft".into(),
            protocol: Protocol::Ssh,
            address: address.into(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CachedItem;
    use opnterm_core::ids::CredentialId;
    use opnterm_core::model::CredentialChoice;
    use opnterm_core::order::OrderKey;
    use opnterm_core::repo::workspace_info_id;
    use opnterm_core::store::RECORD_FORMAT;
    use opnterm_proto::B64;
    use opnterm_sync::{Envelope, envelope};
    use opnterm_vault::{KdfParams, create_server_vault};
    use serde::Serialize;

    struct Fixture {
        vault: UnlockedVault,
        cache: ItemCache,
        ws: WorkspaceId,
    }

    impl Fixture {
        fn new() -> Self {
            let kdf = KdfParams {
                m_kib: 64,
                t: 1,
                p: 1,
            };
            Fixture {
                vault: create_server_vault("pw", kdf).unwrap().0,
                cache: ItemCache::new(Uuid::nil()),
                ws: WorkspaceId(Uuid::from_u128(0xa)),
            }
        }

        fn put_in<T: Serialize>(&mut self, ws: Uuid, id: Uuid, kind: RecordKind, v: Option<&T>) {
            let env = Envelope {
                workspace: ws,
                kind: kind.as_str().into(),
                format: RECORD_FORMAT,
                deleted: v.is_none(),
                updated_at_ms: 1,
                payload: v.map(|v| serde_json::to_value(v).unwrap()),
            };
            let version = 1;
            let ct = envelope::seal(&self.vault, id, version, &env);
            let revision = self.cache.items.len() as u64 + 1;
            self.cache.items.insert(
                id,
                CachedItem {
                    version,
                    revision,
                    ciphertext: B64(ct),
                    workspace: None,
                },
            );
        }

        fn put<T: Serialize>(&mut self, id: Uuid, kind: RecordKind, v: &T) {
            self.put_in(self.ws.0, id, kind, Some(v));
        }

        fn folder(&mut self, n: u128, parent: Option<u128>, name: &str, key: &str) -> FolderId {
            let f = Folder {
                id: FolderId(Uuid::from_u128(n)),
                workspace: self.ws,
                parent: parent.map(|p| FolderId(Uuid::from_u128(p))),
                name: name.into(),
                sort_mode: SortMode::Custom,
                order_key: OrderKey(key.into()),
                defaults: HostSettings::default(),
            };
            self.put(f.id.0, RecordKind::Folder, &f);
            f.id
        }

        fn host(&mut self, n: u128, folder: Option<u128>, name: &str, addr: &str) -> Host {
            let h = Host {
                id: HostId(Uuid::from_u128(n)),
                workspace: self.ws,
                folder: folder.map(|p| FolderId(Uuid::from_u128(p))),
                name: name.into(),
                protocol: Protocol::Ssh,
                address: addr.into(),
                port: None,
                order_key: OrderKey(format!("a{n}")),
                settings: HostSettings::default(),
            };
            self.put(h.id.0, RecordKind::Host, &h);
            h
        }

        fn view(&self) -> VaultView {
            VaultView::decrypt(&self.vault, &self.cache, "https://s.example")
        }
    }

    #[test]
    fn the_web_page_reads_workspace_sealed_items() {
        use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
        use opnterm_sync::envelope::ItemKey;
        use opnterm_vault::WorkspaceKey;
        let mut f = Fixture::new();
        let key = WorkspaceKey::generate();
        f.put(
            workspace_key_id(f.ws),
            RecordKind::WorkspaceKey,
            &WorkspaceKeyRecord::new(&key),
        );
        for (n, name) in [(1, "one"), (2, "two")] {
            let h = f.host(n, None, name, "192.0.2.1");
            let env = Envelope {
                workspace: f.ws.0,
                kind: "host".into(),
                format: RECORD_FORMAT,
                deleted: false,
                updated_at_ms: 1,
                payload: Some(serde_json::to_value(&h).unwrap()),
            };
            let ct = envelope::seal_with(ItemKey::Workspace(f.ws.0, &key), h.id.0, 2, &env);
            let item = f.cache.items.get_mut(&h.id.0).unwrap();
            item.version = 2;
            item.ciphertext = B64(ct);
        }
        for item in f.cache.items.values_mut() {
            item.workspace = Some(f.ws.0);
        }
        let v = f.view();
        assert_eq!((v.workspaces.len(), v.unreadable), (1, 0));
        let mut names: Vec<_> = v.workspaces[0].hosts.iter().map(|h| &h.name).collect();
        names.sort();
        assert_eq!(names, ["one", "two"]);
        // Without the key they are counted, not shown.
        f.cache.items.remove(&workspace_key_id(f.ws));
        let v = f.view();
        assert_eq!((v.workspaces.len(), v.unreadable), (0, 2));
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Folder { name, depth, .. } => format!("{depth}:{name}/"),
                Row::Host { name, depth, .. } => format!("{depth}:{name}"),
            })
            .collect()
    }

    #[test]
    fn tree_search_and_workspaces() {
        let mut f = Fixture::new();
        f.put(
            workspace_info_id(f.ws),
            RecordKind::WorkspaceInfo,
            &WorkspaceInfo {
                name: "Office".into(),
            },
        );
        let servers = f.folder(1, None, "Servers", "a1");
        f.folder(2, Some(1), "Web", "a1");
        f.host(10, Some(2), "nginx-1", "10.0.0.5");
        f.host(11, Some(1), "db", "10.0.0.9");
        f.host(12, None, "router", "192.168.1.1");
        // A deleted workspace's items do not show; nor do unreadable items.
        let gone = Uuid::from_u128(0xb);
        f.put_in(
            gone,
            Uuid::from_u128(99),
            RecordKind::WorkspaceInfo,
            None::<&WorkspaceInfo>,
        );
        f.put_in(
            gone,
            Uuid::from_u128(98),
            RecordKind::Host,
            Some(&serde_json::json!({"not": "a host"})),
        );
        f.cache.items.insert(
            Uuid::from_u128(97),
            CachedItem {
                version: 1,
                revision: 50,
                ciphertext: B64(vec![1, 2, 3]),
                workspace: None,
            },
        );
        // A workspace's key is not something to show, nor a workspace.
        f.put_in(
            Uuid::from_u128(0xc),
            Uuid::from_u128(96),
            RecordKind::WorkspaceKey,
            Some(&serde_json::json!({"key": "", "fingerprint": ""})),
        );
        let v = f.view();
        assert_eq!(v.workspaces.len(), 1);
        assert_eq!(v.unreadable, 2);
        let ws = &v.workspaces[0];
        assert_eq!(ws.name(), "Office");

        assert_eq!(
            names(&rows(ws, "", &HashSet::new())),
            ["0:Servers/", "0:router"]
        );
        let open: HashSet<_> = [servers].into();
        assert_eq!(
            names(&rows(ws, "", &open)),
            ["0:Servers/", "1:Web/", "1:db", "0:router"]
        );
        // Search opens the folders on the way to a match, by name or address.
        assert_eq!(
            names(&rows(ws, " NGINX ", &HashSet::new())),
            ["0:Servers/", "1:Web/", "2:nginx-1"]
        );
        assert_eq!(names(&rows(ws, "192.168", &HashSet::new())), ["0:router"]);
        assert_eq!(
            names(&rows(ws, "web", &HashSet::new())),
            ["0:Servers/", "1:Web/"]
        );
        assert!(rows(ws, "nothing", &HashSet::new()).is_empty());
    }

    #[test]
    fn details_and_copies_come_from_the_resolved_credential() {
        let mut f = Fixture::new();
        let cred = Credential {
            notes: String::new(),
            id: CredentialId(Uuid::from_u128(5)),
            workspace: f.ws,
            name: "Admin".into(),
            username: "root".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "hunter2".into(),
            },
        };
        f.put(cred.id.0, RecordKind::Credential, &cred);
        // The folder says "use the Admin credential"; the host inherits it.
        let mut folder = Folder {
            id: FolderId(Uuid::from_u128(1)),
            workspace: f.ws,
            parent: None,
            name: "Lab".into(),
            sort_mode: SortMode::Custom,
            order_key: OrderKey("a1".into()),
            defaults: HostSettings::default(),
        };
        folder.defaults.credential = CredentialChoice::Saved(cred.id);
        f.put(folder.id.0, RecordKind::Folder, &folder);
        let h = f.host(10, Some(1), "box", "box.lan");
        f.put(
            Uuid::from_u128(77),
            RecordKind::KnownHost,
            &KnownHostEntry {
                host: "BOX.lan".into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "SHA256:abc".into(),
            },
        );
        // A host of its own key.
        let mut keyed = f.host(11, None, "keyed", "k.lan");
        keyed.settings.credential = CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId(Uuid::from_u128(6)),
            workspace: f.ws,
            name: String::new(),
            username: "deploy".into(),
            domain: None,
            kind: CredentialKind::VaultKey {
                private_key: "-----BEGIN KEY-----".into(),
                passphrase: None,
            },
        }));
        f.put(keyed.id.0, RecordKind::Host, &keyed);
        f.host(12, None, "ask", "a.lan");

        let v = f.view();
        let ws = &v.workspaces[0];
        assert_eq!(ws.name(), "Workspace");
        let d = host_details(ws, h.id).unwrap();
        assert_eq!(d.folder_path, "Lab");
        assert_eq!(d.port, Some(22));
        assert_eq!(d.username.as_deref(), Some("root"));
        assert!(d.has_password && !d.has_key);
        assert_eq!(d.sign_in, "a saved password (\u{201c}Admin\u{201d})");
        assert_eq!(d.host_keys, ["ssh-ed25519 SHA256:abc"]);
        assert_eq!(
            copy_text(ws, h.id, CopyWhat::Password).unwrap().as_str(),
            "hunter2"
        );
        assert!(copy_text(ws, h.id, CopyWhat::PrivateKey).is_none());

        let d = host_details(ws, keyed.id).unwrap();
        assert!(d.has_key && !d.has_password);
        assert_eq!(
            copy_text(ws, keyed.id, CopyWhat::PrivateKey)
                .unwrap()
                .as_str(),
            "-----BEGIN KEY-----"
        );
        assert_eq!(
            copy_text(ws, keyed.id, CopyWhat::Username)
                .unwrap()
                .as_str(),
            "deploy"
        );

        let ask = HostId(Uuid::from_u128(12));
        let d = host_details(ws, ask).unwrap();
        assert_eq!(d.sign_in, "asks every time");
        assert_eq!(d.username, None);
        assert!(copy_text(ws, ask, CopyWhat::Username).is_none());
        assert_eq!(
            copy_text(ws, ask, CopyWhat::Address).unwrap().as_str(),
            "a.lan"
        );
        // Nothing secret in what the details pane holds.
        assert!(!format!("{:?}", host_details(ws, h.id)).contains("hunter2"));
    }
}

#[cfg(test)]
mod drawer_tests {
    use super::*;

    #[test]
    fn the_choice_round_trips_and_falls_back_to_all() {
        let (a, b) = (WorkspaceId::new(), WorkspaceId::new());
        let all = [a, b];
        assert_eq!(drawer_choice(Some(&drawer_key(Some(b))), &all), Some(b));
        assert_eq!(drawer_key(None), "all");
        assert_eq!(drawer_choice(Some("all"), &all), None);
        assert_eq!(drawer_choice(None, &all), None);
        // A workspace that is gone, or something unreadable.
        assert_eq!(drawer_choice(Some(&drawer_key(Some(a))), &[b]), None);
        assert_eq!(drawer_choice(Some("nonsense"), &all), None);
    }

    #[test]
    fn only_the_chosen_workspace_shows_on_a_phone_unless_searching() {
        let (a, b) = (WorkspaceId::new(), WorkspaceId::new());
        assert!(drawer_shows(a, Some(a), true, ""));
        assert!(!drawer_shows(b, Some(a), true, ""));
        assert!(!drawer_shows(b, Some(a), true, "  "));
        assert!(drawer_shows(b, Some(a), true, "web"));
        assert!(drawer_shows(b, None, true, ""));
        // A wide screen lists every workspace, whatever was chosen.
        assert!(drawer_shows(b, Some(a), false, ""));
    }
}
