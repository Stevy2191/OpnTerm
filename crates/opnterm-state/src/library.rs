// SPDX-License-Identifier: GPL-3.0-or-later
//! Sidebar edits that are not rendering: new-item positions, drag-and-drop
//! targets, folder trees, paths and device types.

use std::collections::HashSet;

use opnterm_core::export::Selection;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::folder_chain;
use opnterm_core::model::{DeviceProfile, Folder, Host, SortMode};
use opnterm_core::order::{NodeRef, OrderKey, sorted_children};
use opnterm_core::repo::WorkspaceSnapshot;

use crate::sidebar::{DropError, DropPlan, plan_drop};

/// A new folder named `name` in `parent` (top level when `None`), after
/// the folders already there. Leading and trailing spaces are trimmed; an
/// empty name is refused.
pub fn new_folder(
    snap: &WorkspaceSnapshot,
    workspace: WorkspaceId,
    parent: Option<FolderId>,
    name: &str,
) -> Result<Folder, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name for the folder.".into());
    }
    Ok(Folder {
        id: FolderId::new(),
        workspace,
        parent,
        name: name.to_string(),
        sort_mode: SortMode::Custom,
        order_key: next_order_key(snap, parent, true),
        defaults: Default::default(),
    })
}

/// The key for a new folder (`folder`) or host placed after the last one of
/// its kind in `parent`.
pub fn next_order_key(
    snap: &WorkspaceSnapshot,
    parent: Option<FolderId>,
    folder: bool,
) -> OrderKey {
    let last = if folder {
        snap.folders
            .iter()
            .filter(|f| f.parent == parent)
            .map(|f| &f.order_key)
            .max()
    } else {
        snap.hosts
            .iter()
            .filter(|h| h.folder == parent)
            .map(|h| &h.order_key)
            .max()
    };
    OrderKey::between(last, None)
}

/// Where a dragged row lands relative to the row under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    Before,
    After,
    Into,
}

/// The drop place for a pointer at `frac` (0 = top, 1 = bottom) of a row.
/// Folder rows take drops into them in their middle half.
pub fn drop_place(frac: f32, target_is_folder: bool) -> DropPlace {
    if target_is_folder {
        if frac < 0.25 {
            DropPlace::Before
        } else if frac > 0.75 {
            DropPlace::After
        } else {
            DropPlace::Into
        }
    } else if frac < 0.5 {
        DropPlace::Before
    } else {
        DropPlace::After
    }
}

/// What the pointer is over during a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Node(NodeRef, DropPlace),
    /// The workspace header: the end of the top level.
    Root,
}

fn parent_of(snap: &WorkspaceSnapshot, n: NodeRef) -> Option<Option<FolderId>> {
    match n {
        NodeRef::Folder(id) => snap.folders.iter().find(|f| f.id == id).map(|f| f.parent),
        NodeRef::Host(id) => snap.hosts.iter().find(|h| h.id == id).map(|h| h.folder),
    }
}

fn sort_mode(snap: &WorkspaceSnapshot, parent: Option<FolderId>) -> SortMode {
    parent
        .and_then(|p| snap.folders.iter().find(|f| f.id == p))
        .map_or(SortMode::Custom, |f| f.sort_mode)
}

/// The parent and index (among the parent's children without `dragged`, as
/// [`plan_drop`] expects) for a drop. `None` when the drop changes nothing
/// or the target is gone.
pub fn drop_location(
    snap: &WorkspaceSnapshot,
    dragged: NodeRef,
    target: DropTarget,
) -> Option<(Option<FolderId>, usize)> {
    match target {
        DropTarget::Root => Some((None, usize::MAX)),
        DropTarget::Node(t, _) if t == dragged => None,
        DropTarget::Node(NodeRef::Folder(f), DropPlace::Into) => Some((Some(f), usize::MAX)),
        // A host cannot hold anything: "into" a host means after it.
        DropTarget::Node(t, place) => {
            let parent = parent_of(snap, t)?;
            let siblings: Vec<NodeRef> =
                sorted_children(&snap.folders, &snap.hosts, parent, sort_mode(snap, parent))
                    .into_iter()
                    .filter(|n| *n != dragged)
                    .collect();
            let pos = siblings.iter().position(|n| *n == t)?;
            let index = match place {
                DropPlace::Before => pos,
                DropPlace::After | DropPlace::Into => pos + 1,
            };
            Some((parent, index))
        }
    }
}

/// A folder or host record to save.
#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    Folder(Folder),
    Host(Host),
}

/// Plans a drop and returns the moved record to save, or `Ok(None)` when
/// nothing changes.
pub fn plan_move(
    snap: &WorkspaceSnapshot,
    dragged: NodeRef,
    target: DropTarget,
) -> Result<Option<Record>, DropError> {
    let Some((parent, index)) = drop_location(snap, dragged, target) else {
        return Ok(None);
    };
    let DropPlan { parent, order_key } = plan_drop(snap, dragged, parent, index)?;
    Ok(match dragged {
        NodeRef::Folder(id) => snap.folders.iter().find(|f| f.id == id).map(|f| {
            let mut f = f.clone();
            f.parent = parent;
            f.order_key = order_key;
            Record::Folder(f)
        }),
        NodeRef::Host(id) => snap.hosts.iter().find(|h| h.id == id).map(|h| {
            let mut h = h.clone();
            h.folder = parent;
            h.order_key = order_key;
            Record::Host(h)
        }),
    })
}

/// `folder` and every folder below it, and every host in them. Safe against
/// parent cycles.
pub fn subtree(snap: &WorkspaceSnapshot, folder: FolderId) -> (Vec<FolderId>, Vec<HostId>) {
    let mut folders = vec![folder];
    let mut seen: HashSet<FolderId> = HashSet::from([folder]);
    let mut i = 0;
    while i < folders.len() {
        let cur = folders[i];
        for f in snap.folders.iter().filter(|f| f.parent == Some(cur)) {
            if seen.insert(f.id) {
                folders.push(f.id);
            }
        }
        i += 1;
    }
    let hosts = snap
        .hosts
        .iter()
        .filter(|h| h.folder.is_some_and(|f| seen.contains(&f)))
        .map(|h| h.id)
        .collect();
    (folders, hosts)
}

/// "Home › Network › Legacy": the workspace name, then the folders down to
/// `folder`.
pub fn folder_path(
    snap: &WorkspaceSnapshot,
    workspace_name: &str,
    folder: Option<FolderId>,
) -> String {
    let chain = folder_chain(&snap.folders, folder);
    std::iter::once(workspace_name)
        .chain(chain.iter().rev().map(|f| f.name.as_str()))
        .collect::<Vec<_>>()
        .join(" \u{203a} ")
}

/// Every folder of the workspace with its path below the workspace, in
/// sidebar (custom) order, for a folder picker.
pub fn folder_choices(snap: &WorkspaceSnapshot) -> Vec<(FolderId, String)> {
    fn walk(
        snap: &WorkspaceSnapshot,
        parent: Option<FolderId>,
        prefix: &str,
        seen: &mut HashSet<FolderId>,
        out: &mut Vec<(FolderId, String)>,
    ) {
        for n in sorted_children(&snap.folders, &[], parent, sort_mode(snap, parent)) {
            let NodeRef::Folder(id) = n else { continue };
            if !seen.insert(id) {
                continue;
            }
            let Some(f) = snap.folders.iter().find(|f| f.id == id) else {
                continue;
            };
            let path = if prefix.is_empty() {
                f.name.clone()
            } else {
                format!("{prefix} \u{203a} {}", f.name)
            };
            out.push((id, path.clone()));
            walk(snap, Some(id), &path, seen, out);
        }
    }
    let mut out = Vec::new();
    walk(snap, None, "", &mut HashSet::new(), &mut out);
    out
}

/// The other sort mode (the folder row's Custom / A–Z toggle).
pub fn toggled_sort(f: &Folder) -> Folder {
    let mut f = f.clone();
    f.sort_mode = match f.sort_mode {
        SortMode::Custom => SortMode::Alphabetical,
        SortMode::Alphabetical => SortMode::Custom,
    };
    f
}

/// Label of a sort mode on a folder row.
pub fn sort_label(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Custom => "Custom",
        SortMode::Alphabetical => "A\u{2013}Z",
    }
}

/// Named device types offered besides auto-detect.
pub const DEVICE_TYPES: &[&str] = &["Cisco IOS", "Juniper Junos", "Linux"];

pub fn device_label(d: &DeviceProfile) -> String {
    match d {
        DeviceProfile::Auto => "Auto-detect".into(),
        DeviceProfile::Named(n) => n.clone(),
    }
}

/// Auto-detect followed by [`DEVICE_TYPES`].
pub fn device_choices() -> Vec<DeviceProfile> {
    std::iter::once(DeviceProfile::Auto)
        .chain(
            DEVICE_TYPES
                .iter()
                .map(|n| DeviceProfile::Named((*n).into())),
        )
        .collect()
}

/// What "Export…" on a row exports.
pub fn export_selection(node: NodeRef) -> Selection {
    match node {
        NodeRef::Folder(f) => Selection {
            folders: vec![f],
            hosts: Vec::new(),
        },
        NodeRef::Host(h) => Selection {
            folders: Vec::new(),
            hosts: vec![h],
        },
    }
}

/// A file name for an export of `name`: unsafe characters replaced, with
/// the `.opnterm` extension.
pub fn export_file_name(name: &str) -> String {
    let safe: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches('.').trim();
    let safe = if safe.is_empty() { "export" } else { safe };
    format!("{safe}.opnterm")
}
