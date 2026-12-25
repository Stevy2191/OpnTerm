// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server can run by itself (#131): the SSH hosts it can sign in
//! to with nobody there, and the snippets it can run on each. The apps
//! offer these for a scheduled snippet and for tunnels on the server.

use crate::hub_target::{TargetUse, target_for};
use crate::ids::{HostId, SnippetId};
use crate::model::{Host, Protocol, Snippet, Workspace};
use crate::repo::WorkspaceSnapshot;
use crate::snippets::placeholders;

/// An SSH host the server can run snippets on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub host: HostId,
    pub name: String,
    /// "10.0.0.5:22".
    pub address: String,
    /// Whether the person may change what the server runs there: not a User
    /// of a shared workspace.
    pub can_edit: bool,
    /// The snippets it can run there: `(id, name)`, by name.
    pub snippets: Vec<(SnippetId, String)>,
}

/// Why the server can't reach `host` with nobody there; `Ok`: it can.
pub fn reachable(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> Result<(), String> {
    target_for(host, snap, ws, TargetUse::Unattended).map(|_| ())
}

/// The SSH hosts of a workspace the server can run snippets on, by name.
/// `can_edit`: the person's role lets them change the workspace.
pub fn places(snap: &WorkspaceSnapshot, ws: &Workspace, can_edit: bool) -> Vec<Place> {
    let mut out: Vec<Place> = snap
        .hosts
        .iter()
        .filter(|h| h.protocol == Protocol::Ssh && reachable(h, snap, ws).is_ok())
        .map(|h| Place {
            host: h.id,
            name: h.name.clone(),
            address: format!("{}:{}", h.address, h.effective_port().unwrap_or(22)),
            can_edit,
            snippets: snippets(snap, h.id),
        })
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Those of `all` a new scheduled snippet can go to.
pub fn for_schedule(all: &[Place]) -> Vec<Place> {
    all.iter().filter(|p| p.can_edit).cloned().collect()
}

/// The snippets meant for `host` that run with nobody there to fill in a
/// value.
fn snippets(snap: &WorkspaceSnapshot, host: HostId) -> Vec<(SnippetId, String)> {
    let runs = |s: &&Snippet| {
        (s.hosts.is_empty() || s.hosts.contains(&host))
            && !s.body.trim().is_empty()
            && placeholders(&s.body).is_empty()
    };
    let mut out: Vec<(SnippetId, String)> = snap
        .snippets
        .iter()
        .filter(runs)
        .map(|s| (s.id, s.name.clone()))
        .collect();
    out.sort_by_key(|(_, n)| n.to_lowercase());
    out
}
