// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Folder, Host, Protocol, SortMode, Workspace, WorkspaceKind};
use opnterm_core::order::{NodeRef, OrderKey, sorted_children};
use opnterm_core::repo::WorkspaceSnapshot;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct WorkspaceView {
    pub workspace: Workspace,
    pub locked: bool,
    pub snapshot: Option<WorkspaceSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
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
    },
    Host {
        id: HostId,
        depth: u8,
        name: String,
        protocol: Protocol,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropPlan {
    pub parent: Option<FolderId>,
    pub order_key: OrderKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropError {
    IntoOwnDescendant,
    AlphabeticalFolder,
}

fn subtitle(kind: &WorkspaceKind) -> Option<String> {
    match kind {
        WorkspaceKind::Local => None,
        WorkspaceKind::Server { url } => {
            let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
            let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
            Some(host.to_string())
        }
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
    filter: Option<&'a str>,
    visible: Option<HashSet<FolderId>>,
    expanded: &'a HashSet<FolderId>,
    seen: HashSet<FolderId>,
}

fn host_matches(h: &Host, needle: &str) -> bool {
    h.name.to_lowercase().contains(needle) || h.address.to_lowercase().contains(needle)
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
                    });
                    if expanded {
                        self.emit(Some(fid), f.sort_mode, depth.saturating_add(1), out);
                    }
                }
                NodeRef::Host(hid) => {
                    let Some(h) = snap.hosts.iter().find(|h| h.id == hid) else {
                        continue;
                    };
                    if let Some(n) = self.filter
                        && !host_matches(h, n)
                    {
                        continue;
                    }
                    out.push(Row::Host {
                        id: hid,
                        depth,
                        name: h.name.clone(),
                        protocol: h.protocol,
                    });
                }
            }
        }
    }
}

pub fn build_rows(views: &[WorkspaceView], filter: &str, expanded: &HashSet<FolderId>) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let filter = (!needle.is_empty()).then_some(needle.as_str());
    let mut out = Vec::new();
    for v in views {
        out.push(Row::WorkspaceHeader {
            id: v.workspace.id,
            name: v.workspace.name.clone(),
            subtitle: subtitle(&v.workspace.kind),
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
            filter,
            visible,
            expanded,
            seen: HashSet::new(),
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
