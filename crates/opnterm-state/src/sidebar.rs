// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::about::host_matches;
use opnterm_core::ids::{AccountId, FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::folder_chain;
use opnterm_core::model::{
    CredentialChoice, Folder, Host, HostSettings, Protocol, SortMode, UPDATE_TO_OPEN, Workspace,
    WorkspaceKind,
};
use opnterm_core::order::{NodeRef, OrderKey, sorted_children};
use opnterm_core::repo::WorkspaceSnapshot;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct WorkspaceView {
    pub workspace: Workspace,
    pub locked: bool,
    pub snapshot: Option<WorkspaceSnapshot>,
    /// The server account the workspace belongs to.
    pub account: Option<AccountLabel>,
}

/// What the sidebar shows over an account's workspaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountLabel {
    pub id: AccountId,
    pub email: String,
    /// The server's host name.
    pub host: String,
}

/// What the sidebar (and host search) shows: everything, one account, or
/// the Local workspaces. Kept per device in the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarScope {
    #[default]
    All,
    Account(AccountId),
    Local,
}

impl SidebarScope {
    /// The settings value: "all", "local" or "account:<uuid>".
    pub fn key(self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Local => "local".into(),
            Self::Account(a) => format!("account:{}", a.0),
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "local" => Self::Local,
            _ => s
                .strip_prefix("account:")
                .and_then(|u| uuid::Uuid::parse_str(u).ok())
                .map_or(Self::All, |u| Self::Account(AccountId(u))),
        }
    }

    /// Whether a workspace is shown in this scope. A 3.1 server workspace
    /// not yet tied to an account shows under "All" only.
    pub fn shows(self, v: &WorkspaceView) -> bool {
        match self {
            Self::All => true,
            Self::Local => matches!(v.workspace.kind, WorkspaceKind::Local),
            Self::Account(a) => v.account.as_ref().is_some_and(|l| l.id == a),
        }
    }
}

/// The views in `scope`.
pub fn scope_views(views: Vec<WorkspaceView>, scope: SidebarScope) -> Vec<WorkspaceView> {
    views.into_iter().filter(|v| scope.shows(v)).collect()
}

/// The entries of the account switcher: "All", each account by
/// "email · host", and "Local".
pub fn scope_choices(accounts: &[AccountLabel]) -> Vec<(SidebarScope, String)> {
    let mut out = vec![(SidebarScope::All, "All".to_string())];
    for a in accounts {
        out.push((
            SidebarScope::Account(a.id),
            format!("{} \u{b7} {}", a.email, a.host),
        ));
    }
    out.push((
        SidebarScope::Local,
        opnterm_core::words::THIS_COMPUTER_TITLE.to_string(),
    ));
    out
}

/// How many hosts match `filter` in the workspaces `scope` hides (#90):
/// the sidebar offers "Show all" when its search leaves them out. None
/// without a search, or when everything shows.
pub fn hidden_matches(views: &[WorkspaceView], scope: SidebarScope, filter: &str) -> usize {
    if scope == SidebarScope::All || filter.trim().is_empty() {
        return 0;
    }
    let hidden: Vec<WorkspaceView> = views.iter().filter(|v| !scope.shows(v)).cloned().collect();
    build_rows(&hidden, filter, &HashSet::new())
        .iter()
        .filter(|r| matches!(r, Row::Host { .. }))
        .count()
}

/// One group of the sidebar's workspace picker (#101): "This computer", or
/// a server account ("email · host"), with its workspaces in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceGroup {
    pub title: String,
    pub workspaces: Vec<(WorkspaceId, String)>,
}

/// The workspace picker's list: the Local workspaces under "This
/// computer" first, then each server account's (in the order the
/// accounts first appear), then server workspaces not tied to an account
/// under their server's host name.
pub fn workspace_groups(views: &[WorkspaceView]) -> Vec<WorkspaceGroup> {
    let mut groups: Vec<WorkspaceGroup> = Vec::new();
    let mut add = |title: String, v: &WorkspaceView| {
        let item = (v.workspace.id, v.workspace.name.clone());
        match groups.iter_mut().find(|g| g.title == title) {
            Some(g) => g.workspaces.push(item),
            None => groups.push(WorkspaceGroup {
                title,
                workspaces: vec![item],
            }),
        }
    };
    for v in views
        .iter()
        .filter(|v| matches!(v.workspace.kind, WorkspaceKind::Local))
    {
        add(opnterm_core::words::THIS_COMPUTER_TITLE.to_string(), v);
    }
    for v in views.iter().filter(|v| v.account.is_some()) {
        let a = v.account.as_ref().expect("filtered");
        add(format!("{} \u{b7} {}", a.email, a.host), v);
    }
    for v in views
        .iter()
        .filter(|v| v.account.is_none() && !matches!(v.workspace.kind, WorkspaceKind::Local))
    {
        add(subtitle(&v.workspace.kind).unwrap_or_default(), v);
    }
    groups
}

/// The workspace that is open: the saved one while it is still here, else
/// the first of the menu's workspaces (the local one when there is one). If
/// the saved one is gone and that first one is locked, an unlocked account's
/// workspace comes before it: nobody is asked for a password they don't need.
pub fn shown_workspace(views: &[WorkspaceView], saved: Option<WorkspaceId>) -> Option<WorkspaceId> {
    let find = |w: WorkspaceId| views.iter().find(|v| v.workspace.id == w);
    if let Some(w) = saved.filter(|w| find(*w).is_some()) {
        return Some(w);
    }
    let first = workspace_groups(views)
        .iter()
        .flat_map(|g| g.workspaces.iter().map(|(id, _)| *id))
        .next()?;
    if saved.is_some() && find(first).is_some_and(|v| v.locked) {
        let open = views.iter().find(|v| v.account.is_some() && !v.locked);
        return Some(open.map_or(first, |v| v.workspace.id));
    }
    Some(first)
}

/// The workspace to open when the open one, of account `account`, is gone:
/// the account's first. The one made at sign-in is replaced by the account's
/// own at the first sync. `None` when the account is gone too, or locked.
pub fn same_account_workspace(views: &[WorkspaceView], account: AccountId) -> Option<WorkspaceId> {
    views
        .iter()
        .find(|v| !v.locked && v.account.as_ref().is_some_and(|a| a.id == account))
        .map(|v| v.workspace.id)
}

/// One entry of the workspace switcher's dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceMenuItem {
    /// The local workspace, which works without a server.
    Local,
    Workspace {
        id: WorkspaceId,
        name: String,
        locked: bool,
    },
    NewWorkspace,
    Manage,
}

/// The switcher's dropdown: Local first (when there is a local workspace),
/// then the other workspaces in their order, then "+ New workspace" and
/// "Manage...". The local workspace is not listed twice.
pub fn workspace_menu(views: &[WorkspaceView]) -> Vec<WorkspaceMenuItem> {
    let local = local_workspace(views);
    let mut out = Vec::new();
    if local.is_some() {
        out.push(WorkspaceMenuItem::Local);
    }
    out.extend(
        views
            .iter()
            .filter(|v| Some(v.workspace.id) != local)
            .map(|v| WorkspaceMenuItem::Workspace {
                id: v.workspace.id,
                name: v.workspace.name.clone(),
                locked: v.locked,
            }),
    );
    out.push(WorkspaceMenuItem::NewWorkspace);
    out.push(WorkspaceMenuItem::Manage);
    out
}

/// The local workspace [`WorkspaceMenuItem::Local`] stands for: the first
/// local one.
pub fn local_workspace(views: &[WorkspaceView]) -> Option<WorkspaceId> {
    views
        .iter()
        .find(|v| matches!(v.workspace.kind, WorkspaceKind::Local))
        .map(|v| v.workspace.id)
}

/// What picking a switcher entry opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuPick {
    pub workspace: WorkspaceId,
    /// It is locked: ask to unlock it.
    pub unlock: bool,
}

/// The workspace a switcher entry opens; None for "+ New workspace" and
/// "Manage...", which open dialogs instead.
pub fn menu_pick(views: &[WorkspaceView], item: &WorkspaceMenuItem) -> Option<MenuPick> {
    let id = match item {
        WorkspaceMenuItem::Local => local_workspace(views)?,
        WorkspaceMenuItem::Workspace { id, .. } => *id,
        WorkspaceMenuItem::NewWorkspace | WorkspaceMenuItem::Manage => return None,
    };
    let v = views.iter().find(|v| v.workspace.id == id)?;
    Some(MenuPick {
        workspace: id,
        unlock: v.locked,
    })
}

/// The workspaces the sidebar lists: only `shown`, except while searching,
/// which looks across every workspace (the rows say which one a host is in).
pub fn sidebar_views(
    views: Vec<WorkspaceView>,
    shown: Option<WorkspaceId>,
    filter: &str,
) -> Vec<WorkspaceView> {
    if !filter.trim().is_empty() {
        return views;
    }
    views
        .into_iter()
        .filter(|v| Some(v.workspace.id) == shown)
        .collect()
}

/// The workspace New host, New folder and Credentials act on: the
/// selection's when it is unlocked; else the shown one when unlocked; else the first unlocked one.
pub fn target_workspace(
    selected: Option<WorkspaceId>,
    shown: Option<WorkspaceId>,
    workspaces: &[WorkspaceId],
    unlocked: impl Fn(WorkspaceId) -> bool,
) -> Option<WorkspaceId> {
    selected
        .filter(|w| unlocked(*w))
        .or_else(|| shown.filter(|w| unlocked(*w)))
        .or_else(|| workspaces.iter().copied().find(|w| unlocked(*w)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Over the workspaces of one server account.
    AccountHeader {
        account: AccountId,
        email: String,
        host: String,
        /// The account's first workspace below (for the row's actions).
        first: WorkspaceId,
    },
    WorkspaceHeader {
        id: WorkspaceId,
        name: String,
        subtitle: Option<String>,
    },
    Locked {
        workspace: WorkspaceId,
    },
    Folder {
        id: FolderId,
        depth: u8,
        name: String,
        sort: SortMode,
        expanded: bool,
        /// Its colour and icon (#103).
        look: RowLook,
    },
    Host {
        id: HostId,
        depth: u8,
        name: String,
        protocol: Protocol,
        /// "user@address", with ":port" when it is not the protocol's
        /// default; just the address when no user name is known.
        address: String,
        /// Its colour, icon and tags (#103).
        look: RowLook,
        /// Listed under another host (one level deeper than it).
        nested: bool,
    },
}

pub use opnterm_core::about::{RowLook, parent_of_host};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropPlan {
    pub parent: Option<FolderId>,
    pub order_key: OrderKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropError {
    IntoOwnDescendant,
    AlphabeticalFolder,
    /// A host of a type only a newer OpnTerm knows: it can't be saved.
    NewerHost,
}

/// The host part of a server URL.
pub fn server_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_string()
}

fn subtitle(kind: &WorkspaceKind) -> Option<String> {
    match kind {
        WorkspaceKind::Local => None,
        WorkspaceKind::Server { url } => Some(server_host(url)),
    }
}

fn parent_of(snap: &WorkspaceSnapshot, id: FolderId) -> Option<FolderId> {
    snap.folders
        .iter()
        .find(|f| f.id == id)
        .and_then(|f| f.parent)
}

/// Marks `start` and its ancestors visible. The walk is bounded so a corrupt
/// parent cycle cannot hang.
fn mark_chain(snap: &WorkspaceSnapshot, start: Option<FolderId>, out: &mut HashSet<FolderId>) {
    let mut cur = start;
    for _ in 0..=snap.folders.len() {
        match cur {
            Some(id) => {
                out.insert(id);
                cur = parent_of(snap, id);
            }
            None => break,
        }
    }
}

struct Walk<'a> {
    snap: &'a WorkspaceSnapshot,
    workspace: &'a Workspace,
    filter: Option<&'a str>,
    visible: Option<HashSet<FolderId>>,
    expanded: &'a HashSet<FolderId>,
    seen: HashSet<FolderId>,
    hosts_seen: HashSet<HostId>,
}

/// The line under a host's name: "user@address[:port]". The user is the
/// one its credential would sign in as, inherited from its folders or the
/// workspace like a connection would; the port only when it is not the
/// protocol's default.
pub fn host_address_line(h: &Host, snap: &WorkspaceSnapshot, workspace: &Workspace) -> String {
    if h.protocol == Protocol::Unknown {
        return UPDATE_TO_OPEN.into();
    }
    if h.protocol == opnterm_core::model::Protocol::Serial {
        return h.settings.serial_device.text();
    }
    let chain = folder_chain(&snap.folders, h.folder);
    let layers = std::iter::once(&h.settings)
        .chain(chain.iter().map(|f| &f.defaults))
        .chain(std::iter::once(&workspace.defaults));
    let user = layers
        .map(|s: &HostSettings| &s.credential)
        .find(|c| !matches!(c, CredentialChoice::Inherit))
        .and_then(|c| match c {
            CredentialChoice::Own(c) => Some(c.username.clone()),
            CredentialChoice::Saved(id) => snap
                .credentials
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.username.clone()),
            CredentialChoice::Inherit => None,
        })
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    let port = h
        .port
        .filter(|p| Some(*p) != h.default_port())
        .map(|p| format!(":{p}"))
        .unwrap_or_default();
    let addr = h.address.trim();
    // An IPv6 address takes brackets before a port: "[fd00::5]:2222".
    let addr = if !port.is_empty() && addr.contains(':') && !addr.starts_with('[') {
        format!("[{addr}]")
    } else {
        addr.to_string()
    };
    match user {
        Some(u) => format!("{u}@{addr}{port}"),
        None => format!("{addr}{port}"),
    }
}

impl Walk<'_> {
    fn emit(&mut self, parent: Option<FolderId>, mode: SortMode, depth: u8, out: &mut Vec<Row>) {
        let snap = self.snap;
        for node in sorted_children(&snap.folders, &snap.hosts, parent, mode) {
            match node {
                NodeRef::Folder(fid) => {
                    if !self.seen.insert(fid) {
                        continue;
                    }
                    if let Some(v) = &self.visible
                        && !v.contains(&fid)
                    {
                        continue;
                    }
                    let Some(f) = snap.folders.iter().find(|f| f.id == fid) else {
                        continue;
                    };
                    let expanded = self.filter.is_some() || self.expanded.contains(&fid);
                    out.push(Row::Folder {
                        id: fid,
                        depth,
                        name: f.name.clone(),
                        sort: f.sort_mode,
                        expanded,
                        look: RowLook {
                            tags: Vec::new(),
                            ..RowLook::of(&f.defaults.about)
                        },
                    });
                    if expanded {
                        self.emit(Some(fid), f.sort_mode, depth.saturating_add(1), out);
                    }
                }
                NodeRef::Host(hid) => {
                    let Some(h) = snap.hosts.iter().find(|h| h.id == hid) else {
                        continue;
                    };
                    // Listed under its parent host instead (#103).
                    if self.nested_under(h).is_some() {
                        continue;
                    }
                    self.emit_host(h, depth, false, out);
                }
            }
        }
    }

    /// The host `h` shows under: its parent, when the parent shows too.
    fn nested_under(&self, h: &Host) -> Option<HostId> {
        let p = parent_of_host(h, &self.snap.hosts)?;
        let parent = self.snap.hosts.iter().find(|x| x.id == p)?;
        match self.filter {
            Some(n) if !self.shows_host(parent, n) => None,
            _ => Some(p),
        }
    }

    /// Whether `h` shows with filter `n`: it matches, or a host under it
    /// does.
    fn shows_host(&self, h: &Host, n: &str) -> bool {
        host_matches(h, n)
            || self
                .snap
                .hosts
                .iter()
                .any(|c| parent_of_host(c, &self.snap.hosts) == Some(h.id) && self.shows_host(c, n))
    }

    /// Host `h`'s row, then the hosts listed under it.
    fn emit_host(&mut self, h: &Host, depth: u8, nested: bool, out: &mut Vec<Row>) {
        let snap = self.snap;
        if let Some(n) = self.filter
            && !self.shows_host(h, n)
        {
            return;
        }
        if !self.hosts_seen.insert(h.id) {
            return;
        }
        let hid = h.id;
        out.push(Row::Host {
            id: hid,
            depth,
            name: h.name.clone(),
            protocol: h.protocol,
            address: host_address_line(h, snap, self.workspace),
            look: RowLook::of(&h.settings.about),
            nested,
        });
        let mut children: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|c| self.nested_under(c) == Some(hid))
            .collect();
        children.sort_by(|a, b| a.order_key.cmp(&b.order_key));
        for c in children {
            self.emit_host(c, depth.saturating_add(1), true, out);
        }
    }
}

pub fn build_rows(views: &[WorkspaceView], filter: &str, expanded: &HashSet<FolderId>) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let filter = (!needle.is_empty()).then_some(needle.as_str());
    // The workspaces of an account stay together under its header, where
    // the account first appears.
    let mut order: Vec<&WorkspaceView> = Vec::with_capacity(views.len());
    for v in views {
        if order.iter().any(|o| std::ptr::eq(*o, v)) {
            continue;
        }
        match &v.account {
            Some(a) => order.extend(
                views
                    .iter()
                    .filter(|x| x.account.as_ref().is_some_and(|l| l.id == a.id)),
            ),
            None => order.push(v),
        }
    }
    let mut out = Vec::new();
    let mut last_account = None;
    for v in order {
        let account = v.account.as_ref().map(|a| a.id);
        if let Some(a) = &v.account
            && last_account != Some(a.id)
        {
            out.push(Row::AccountHeader {
                account: a.id,
                email: a.email.clone(),
                host: a.host.clone(),
                first: v.workspace.id,
            });
        }
        last_account = account;
        out.push(Row::WorkspaceHeader {
            id: v.workspace.id,
            name: v.workspace.name.clone(),
            // The account header names the server.
            subtitle: if v.account.is_some() {
                None
            } else {
                subtitle(&v.workspace.kind)
            },
        });
        if v.locked {
            out.push(Row::Locked {
                workspace: v.workspace.id,
            });
            continue;
        }
        let Some(snap) = &v.snapshot else { continue };
        let visible = filter.map(|n| {
            let mut set = HashSet::new();
            for h in snap.hosts.iter().filter(|h| host_matches(h, n)) {
                mark_chain(snap, h.folder, &mut set);
                // Shown under its parent hosts (#103): their folders too.
                let mut cur = parent_of_host(h, &snap.hosts);
                for _ in 0..64 {
                    let Some(p) = cur.and_then(|p| snap.hosts.iter().find(|x| x.id == p)) else {
                        break;
                    };
                    mark_chain(snap, p.folder, &mut set);
                    cur = parent_of_host(p, &snap.hosts);
                }
            }
            for f in snap
                .folders
                .iter()
                .filter(|f| f.name.to_lowercase().contains(n))
            {
                mark_chain(snap, Some(f.id), &mut set);
            }
            set
        });
        let mut walk = Walk {
            snap,
            workspace: &v.workspace,
            filter,
            visible,
            expanded,
            seen: HashSet::new(),
            hosts_seen: HashSet::new(),
        };
        walk.emit(None, SortMode::Custom, 0, &mut out);
    }
    out
}

fn is_descendant_or_self(snap: &WorkspaceSnapshot, folder: FolderId, candidate: FolderId) -> bool {
    let mut cur = Some(candidate);
    for _ in 0..=snap.folders.len() {
        match cur {
            Some(id) if id == folder => return true,
            Some(id) => cur = parent_of(snap, id),
            None => return false,
        }
    }
    false
}

fn key_of(snap: &WorkspaceSnapshot, n: NodeRef) -> Option<&OrderKey> {
    match n {
        NodeRef::Folder(id) => snap
            .folders
            .iter()
            .find(|f| f.id == id)
            .map(|f| &f.order_key),
        NodeRef::Host(id) => snap.hosts.iter().find(|h| h.id == id).map(|h| &h.order_key),
    }
}

pub fn plan_drop(
    snapshot: &WorkspaceSnapshot,
    dragged: NodeRef,
    new_parent: Option<FolderId>,
    index: usize,
) -> Result<DropPlan, DropError> {
    if let (NodeRef::Folder(f), Some(p)) = (dragged, new_parent)
        && is_descendant_or_self(snapshot, f, p)
    {
        return Err(DropError::IntoOwnDescendant);
    }
    if let NodeRef::Host(id) = dragged
        && snapshot
            .hosts
            .iter()
            .any(|h| h.id == id && h.protocol == Protocol::Unknown)
    {
        return Err(DropError::NewerHost);
    }
    let mode = new_parent
        .and_then(|p| snapshot.folders.iter().find(|f| f.id == p))
        .map_or(SortMode::Custom, |f: &Folder| f.sort_mode);
    let old_parent = match dragged {
        NodeRef::Folder(id) => snapshot
            .folders
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.parent),
        NodeRef::Host(id) => snapshot.hosts.iter().find(|h| h.id == id).map(|h| h.folder),
    };
    if mode == SortMode::Alphabetical && old_parent == Some(new_parent) {
        return Err(DropError::AlphabeticalFolder);
    }
    // Folders and hosts keep separate key sequences, so neighbours are taken
    // from the dragged item's own kind only.
    let same_kind = |n: &NodeRef| {
        matches!(
            (n, dragged),
            (NodeRef::Folder(_), NodeRef::Folder(_)) | (NodeRef::Host(_), NodeRef::Host(_))
        )
    };
    let siblings: Vec<NodeRef> =
        sorted_children(&snapshot.folders, &snapshot.hosts, new_parent, mode)
            .into_iter()
            .filter(|n| *n != dragged)
            .collect();
    let index = if mode == SortMode::Alphabetical {
        siblings.len()
    } else {
        index.min(siblings.len())
    };
    let prev = siblings[..index].iter().rev().find(|n| same_kind(n));
    let next = siblings[index..].iter().find(|n| same_kind(n));
    let prev_key = prev.and_then(|n| key_of(snapshot, *n));
    let next_key = if mode == SortMode::Alphabetical {
        None
    } else {
        next.and_then(|n| key_of(snapshot, *n))
    };
    let prev_key = if mode == SortMode::Alphabetical {
        siblings
            .iter()
            .rev()
            .find(|n| same_kind(n))
            .and_then(|n| key_of(snapshot, *n))
    } else {
        prev_key
    };
    Ok(DropPlan {
        parent: new_parent,
        order_key: OrderKey::between(prev_key, next_key),
    })
}
