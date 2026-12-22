// SPDX-License-Identifier: GPL-3.0-or-later
//! Opened items put together as the workspaces they describe, for the
//! browser and the server (#131). The apps keep records in their own store
//! instead.

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{
    Credential, Folder, Host, HostSettings, Snippet, Workspace, WorkspaceKind,
};
use opnterm_core::network::Network;
use opnterm_core::order::natural_cmp;
use opnterm_core::repo::{KnownHostEntry, WorkspaceInfo, WorkspaceSnapshot};
use opnterm_core::store::RecordKind;
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::Envelope;

/// One workspace with everything in it, readable. Has no `Debug`: it holds
/// credentials.
pub struct OpenedWorkspace {
    pub workspace: Workspace,
    pub snap: WorkspaceSnapshot,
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

/// A record of its kind; counted in `unreadable` when it isn't one.
pub fn parse<T: DeserializeOwned>(v: Value, unreadable: &mut usize) -> Option<T> {
    match serde_json::from_value(v) {
        Ok(t) => Some(t),
        Err(_) => {
            *unreadable += 1;
            None
        }
    }
}

/// The workspaces `envs` describe, by name, and how many items did not
/// parse. A deleted workspace, or one with nothing in it, is left out, as
/// are the account's look and skins (they are no workspace's). A record
/// must name the workspace it is filed under. `server_url`: what the
/// workspaces are on.
pub fn workspaces_from(
    envs: impl IntoIterator<Item = Envelope>,
    server_url: &str,
) -> (Vec<OpenedWorkspace>, usize) {
    let mut parts: BTreeMap<Uuid, Parts> = BTreeMap::new();
    let mut unreadable = 0;
    for env in envs {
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
        let u = &mut unreadable;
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
            // The account's, not a workspace's.
            RecordKind::Look | RecordKind::Skin => continue,
            // Only for opening the workspace's items.
            RecordKind::WorkspaceKey => continue,
            // These never sync.
            RecordKind::ServerSession | RecordKind::SyncConflict | RecordKind::NetworkKey => {
                continue;
            }
        }
        p.live += 1;
    }
    let mut out: Vec<OpenedWorkspace> = parts
        .into_iter()
        .filter(|(_, p)| !p.info_deleted && p.live > 0)
        .map(|(id, p)| p.opened(WorkspaceId(id), server_url))
        .collect();
    out.sort_by(|a, b| {
        natural_cmp(&a.workspace.name, &b.workspace.name)
            .then(a.workspace.id.0.cmp(&b.workspace.id.0))
    });
    (out, unreadable)
}

impl Parts {
    fn opened(self, ws: WorkspaceId, server_url: &str) -> OpenedWorkspace {
        let mut s = WorkspaceSnapshot {
            folders: self.folders,
            hosts: self.hosts,
            credentials: self.credentials,
            known_hosts: self.known_hosts,
            snippets: self.snippets,
            networks: self.networks,
            scripts: self.scripts,
            destinations: self.destinations,
        };
        s.folders.retain(|f| f.workspace == ws);
        s.hosts.retain(|h| h.workspace == ws);
        s.credentials.retain(|c| c.workspace == ws);
        s.snippets.retain(|c| c.workspace == ws);
        s.scripts.retain(|c| c.workspace == ws);
        s.scripts.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        s.destinations.retain(|d| d.workspace == ws);
        s.destinations.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        s.networks.retain(|n| n.workspace == ws);
        s.networks
            .sort_by(|a, b| natural_cmp(&a.name, &b.name).then(a.id.0.cmp(&b.id.0)));
        s.snippets
            .sort_by(|a, b| a.order_key.cmp(&b.order_key).then(a.id.0.cmp(&b.id.0)));
        s.credentials
            .sort_by(|a, b| natural_cmp(&a.name, &b.name).then(a.id.0.cmp(&b.id.0)));
        OpenedWorkspace {
            workspace: Workspace {
                id: ws,
                name: self.name.unwrap_or_else(|| "Workspace".into()),
                kind: WorkspaceKind::Server {
                    url: server_url.to_string(),
                },
                defaults: self.defaults.unwrap_or_default(),
            },
            snap: s,
        }
    }
}
