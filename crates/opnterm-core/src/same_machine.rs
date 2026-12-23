// SPDX-License-Identifier: GPL-3.0-or-later
//! The same machine in several workspaces (#89, #59). Two hosts are the
//! same machine when they reach the same address (any case, spaces
//! trimmed) and port, as the same user, the same way (jump hosts and proxy
//! command); names, folders, ids and credentials' secrets don't matter.
//! Only the device compares: nothing about hosts goes to a server.

use crate::ids::{HostId, WorkspaceId};
use crate::inherit::{folder_chain, resolve};
use crate::jump::jump_chain;
use crate::model::{Credential, CredentialChoice, Folder, Host, Protocol, Workspace};

/// One workspace's records, as the vault has them.
#[derive(Clone, Copy)]
pub struct Space<'a> {
    pub workspace: &'a Workspace,
    pub folders: &'a [Folder],
    pub hosts: &'a [Host],
    pub credentials: &'a [Credential],
}

/// One connection of the way: address, port and user.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Hop {
    address: String,
    port: Option<u16>,
    user: String,
}

/// What makes two hosts the same machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MachineKey {
    protocol: Protocol,
    target: Hop,
    /// The jump hosts, first first; `None`: the way can't be worked out
    /// (a loop or a missing jump host), which matches nothing.
    jumps: Option<Vec<Hop>>,
    proxy: Option<String>,
}

/// The user name the host signs in as: its credential's, the nearest one
/// set (Ask every time keeps a user name too, which resolving drops).
fn user_of(space: &Space, host: &Host) -> String {
    let chain = folder_chain(space.folders, host.folder);
    let layers = std::iter::once(&host.settings.credential)
        .chain(chain.iter().map(|f| &f.defaults.credential))
        .chain(std::iter::once(&space.workspace.defaults.credential));
    for choice in layers {
        match choice {
            CredentialChoice::Inherit => continue,
            CredentialChoice::Saved(id) => {
                return space
                    .credentials
                    .iter()
                    .find(|c| c.id == *id)
                    .map(|c| c.username.trim().to_string())
                    .unwrap_or_default();
            }
            CredentialChoice::Own(c) => return c.username.trim().to_string(),
        }
    }
    String::new()
}

impl MachineKey {
    /// The way to the machine is known (no jump loop or missing jump
    /// host): only then does it match another host.
    pub fn is_known(&self) -> bool {
        // A serial console has no address: which machine it is depends on
        // where the cable goes.
        self.jumps.is_some() && self.protocol != Protocol::Serial
    }
}

fn hop(space: &Space, host: &Host) -> Hop {
    let user = user_of(space, host);
    Hop {
        address: host.address.trim().to_lowercase(),
        port: host.effective_port(),
        user,
    }
}

/// The key of `host` (which need not be saved yet) in `space`.
pub fn machine_key(space: &Space, host: &Host) -> MachineKey {
    let jump_of = |h: &Host| {
        let chain = folder_chain(space.folders, h.folder);
        resolve(h, &chain, space.workspace, space.credentials)
            .jump_host
            .value
    };
    let jumps = jump_chain(host, space.hosts, jump_of)
        .ok()
        .map(|c| c.into_iter().map(|h| hop(space, h)).collect());
    let chain = folder_chain(space.folders, host.folder);
    let proxy = resolve(host, &chain, space.workspace, space.credentials)
        .proxy_command
        .value
        .map(|p| p.trim().to_string());
    MachineKey {
        protocol: host.protocol,
        target: hop(space, host),
        jumps,
        proxy,
    }
}

/// A host of another workspace that is the same machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    pub host: HostId,
    /// Its folders and name: "Lab > switch-1".
    pub path: String,
}

/// "Home · Lab · 10.0.0.2": where a host is (its workspace, then its
/// folders when it has any) and its address, as the palettes show it.
pub fn host_detail(space: &Space, host: &Host) -> String {
    let folders: Vec<&str> = folder_chain(space.folders, host.folder)
        .into_iter()
        .rev()
        .map(|f| f.name.as_str())
        .collect();
    let mut parts = vec![space.workspace.name.clone()];
    if !folders.is_empty() {
        parts.push(folders.join(" > "));
    }
    parts.push(if host.protocol == Protocol::Serial {
        host.settings.serial_device.text()
    } else {
        host.address.clone()
    });
    parts.join(" \u{b7} ")
}

/// "Lab > switch-1": the host's folders, outermost first, then its name.
pub fn host_path(space: &Space, host: &Host) -> String {
    let mut parts: Vec<String> = folder_chain(space.folders, host.folder)
        .into_iter()
        .rev()
        .map(|f| f.name.clone())
        .collect();
    parts.push(host.name.clone());
    parts.join(" > ")
}

/// The hosts of the other workspaces in `spaces` that are the machine
/// `key` names, in the order of `spaces`. Hosts of `own` don't count.
pub fn find_elsewhere(spaces: &[Space], own: WorkspaceId, key: &MachineKey) -> Vec<Elsewhere> {
    if key.jumps.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for space in spaces.iter().filter(|s| s.workspace.id != own) {
        for h in space.hosts {
            if machine_key(space, h) == *key {
                out.push(Elsewhere {
                    workspace: space.workspace.id,
                    workspace_name: space.workspace.name.clone(),
                    host: h.id,
                    path: host_path(space, h),
                });
            }
        }
    }
    out
}

/// The hosts of the other workspaces that reach `address` and `port`
/// (`None`: the protocol's default) as `user`, whatever their route: for
/// imports, whose route isn't known yet.
pub fn find_target_elsewhere(
    spaces: &[Space],
    own: WorkspaceId,
    protocol: Protocol,
    address: &str,
    port: Option<u16>,
    user: &str,
) -> Vec<Elsewhere> {
    let want = Hop {
        address: address.trim().to_lowercase(),
        port: port.or_else(|| protocol.default_port()),
        user: user.trim().to_string(),
    };
    let mut out = Vec::new();
    for space in spaces.iter().filter(|s| s.workspace.id != own) {
        for h in space.hosts.iter().filter(|h| h.protocol == protocol) {
            if hop(space, h) == want {
                out.push(Elsewhere {
                    workspace: space.workspace.id,
                    workspace_name: space.workspace.name.clone(),
                    host: h.id,
                    path: host_path(space, h),
                });
            }
        }
    }
    out
}

/// "This host is already in Home (Lab > switch-1)." — one sentence for
/// the matches, by workspace; empty for none.
pub fn elsewhere_text(found: &[Elsewhere]) -> String {
    if found.is_empty() {
        return String::new();
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for e in found {
        match groups.iter_mut().find(|(n, _)| *n == e.workspace_name) {
            Some((_, paths)) => paths.push(&e.path),
            None => groups.push((&e.workspace_name, vec![&e.path])),
        }
    }
    let parts: Vec<String> = groups
        .into_iter()
        .map(|(name, paths)| format!("{name} ({})", paths.join(", ")))
        .collect();
    format!("This host is already in {}.", parts.join(" and "))
}

/// Hosts that are a machine listed earlier from another workspace (#59),
/// mapped to that first host. `items` is in display order; a second record
/// of a machine in the same workspace is the user's own and stays apart,
/// as does a host whose way can't be worked out.
pub fn twins(
    items: impl IntoIterator<Item = (HostId, WorkspaceId, MachineKey)>,
) -> std::collections::HashMap<HostId, HostId> {
    let mut first: std::collections::HashMap<MachineKey, (HostId, WorkspaceId)> =
        std::collections::HashMap::new();
    let mut out = std::collections::HashMap::new();
    for (host, ws, key) in items {
        if !key.is_known() {
            continue;
        }
        match first.get(&key) {
            Some((id, w)) if *w != ws => {
                out.insert(host, *id);
            }
            Some(_) => {}
            None => {
                first.insert(key, (host, ws));
            }
        }
    }
    out
}
