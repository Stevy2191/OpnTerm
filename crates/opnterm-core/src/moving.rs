// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving hosts and folders to another workspace (#88), so a host lives in
//! one place: the same copy as an export (credentials, host keys and
//! networks go along, with new ids), then the originals are deleted.
//!
//! Two things a copy alone gets wrong are settled here: a moved host (or
//! folder) that inherits its credential from a folder or workspace that
//! stays keeps that credential as its own; and a jump host is never split
//! from the hosts that connect through it.

use std::collections::HashSet;

use crate::export::{ExportBundle, Selection, export_bundle, left_out_text};
use crate::ids::{FolderId, HostId};
use crate::inherit::{folder_chain, resolve};
use crate::model::{CredentialChoice, Folder, Host, Protocol, Workspace};
use crate::repo::WorkspaceSnapshot;

/// What a move does.
#[derive(Clone, Debug)]
pub struct MovePlan {
    /// What is added to the other workspace.
    pub bundle: ExportBundle,
    /// What is deleted from this one afterwards.
    pub hosts: Vec<HostId>,
    pub folders: Vec<FolderId>,
}

/// The folders of `selection` and every folder inside them (everything
/// for an empty selection).
fn moved_folders(snap: &WorkspaceSnapshot, selection: &Selection) -> HashSet<FolderId> {
    if selection.folders.is_empty() && selection.hosts.is_empty() {
        return snap.folders.iter().map(|f| f.id).collect();
    }
    let mut out = HashSet::new();
    let mut stack = selection.folders.clone();
    while let Some(id) = stack.pop() {
        if out.insert(id) {
            stack.extend(
                snap.folders
                    .iter()
                    .filter(|f| f.parent == Some(id))
                    .map(|f| f.id),
            );
        }
    }
    out
}

/// The credential choice met first going up from `start` through folders
/// that stay, then the workspace's; `None` when it all inherits.
fn inherited_from_staying(
    folders: &[Folder],
    start: Option<FolderId>,
    ws: &Workspace,
) -> Option<CredentialChoice> {
    folder_chain(folders, start)
        .into_iter()
        .map(|f| &f.defaults.credential)
        .chain(std::iter::once(&ws.defaults.credential))
        .find(|c| !matches!(c, CredentialChoice::Inherit))
        .cloned()
}

/// Plans moving `selection` (everything when empty) out of workspace `ws`.
/// Errs, in words, when a jump host would be split from a host that
/// connects through it.
pub fn plan_move(
    ws: &Workspace,
    snap: &WorkspaceSnapshot,
    selection: &Selection,
) -> Result<MovePlan, String> {
    let folders = moved_folders(snap, selection);
    // A host of a type only a newer OpnTerm knows can't be copied, so it
    // stays, with the folders it is in.
    let (newer, hosts): (Vec<&Host>, Vec<&Host>) = snap
        .hosts
        .iter()
        .filter(|h| {
            (selection.folders.is_empty() && selection.hosts.is_empty())
                || selection.hosts.contains(&h.id)
                || h.folder.is_some_and(|f| folders.contains(&f))
        })
        .partition(|h| h.protocol == Protocol::Unknown);
    let hosts: HashSet<HostId> = hosts.into_iter().map(|h| h.id).collect();
    if hosts.is_empty() && !newer.is_empty() {
        return Err(left_out_text(newer.len()).unwrap_or_default());
    }
    let kept: HashSet<FolderId> = newer
        .iter()
        .flat_map(|h| folder_chain(&snap.folders, h.folder))
        .map(|f| f.id)
        .collect();
    let name = |id: HostId| {
        snap.hosts
            .iter()
            .find(|h| h.id == id)
            .map_or_else(|| "a host".to_string(), |h| h.name.clone())
    };
    for h in &snap.hosts {
        let chain = folder_chain(&snap.folders, h.folder);
        let jump = resolve(h, &chain, ws, &snap.credentials).jump_host.value;
        let Some(j) = jump.filter(|j| *j != h.id) else {
            continue;
        };
        match (hosts.contains(&h.id), hosts.contains(&j)) {
            (true, false) => {
                return Err(format!(
                    "{} connects through {}, which stays: move them together.",
                    h.name,
                    name(j)
                ));
            }
            (false, true) => {
                return Err(format!(
                    "{} connects through {}, which would move: move them together.",
                    h.name,
                    name(j)
                ));
            }
            _ => {}
        }
    }
    // What is moved keeps the credential it inherits from what stays.
    let mut pinned = snap.clone();
    for f in pinned.folders.iter_mut() {
        let top = folders.contains(&f.id) && !f.parent.is_some_and(|p| folders.contains(&p));
        if top
            && matches!(f.defaults.credential, CredentialChoice::Inherit)
            && let Some(c) = inherited_from_staying(&snap.folders, f.parent, ws)
        {
            f.defaults.credential = c;
        }
    }
    for h in pinned.hosts.iter_mut() {
        let top = hosts.contains(&h.id) && !h.folder.is_some_and(|f| folders.contains(&f));
        if top
            && matches!(h.settings.credential, CredentialChoice::Inherit)
            && let Some(c) = inherited_from_staying(&snap.folders, h.folder, ws)
        {
            h.settings.credential = c;
        }
    }
    let wanted = Selection {
        folders: selection.folders.clone(),
        hosts: selection.hosts.clone(),
    };
    Ok(MovePlan {
        bundle: export_bundle(&pinned, &wanted, true),
        hosts: hosts.into_iter().collect(),
        folders: folders.difference(&kept).copied().collect(),
    })
}
