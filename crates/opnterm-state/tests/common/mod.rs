// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(dead_code)]
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;

pub fn key(n: u32) -> OrderKey {
    let mut k = OrderKey::first();
    for _ in 1..n {
        k = OrderKey::between(Some(&k), None);
    }
    k
}

pub fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

pub fn folder(ws: &Workspace, parent: Option<FolderId>, name: &str, k: u32) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: ws.id,
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: key(k),
        defaults: HostSettings::default(),
    }
}

pub fn host(ws: &Workspace, folder: Option<FolderId>, name: &str, k: u32) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws.id,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: format!("{name}.lan"),
        port: None,
        order_key: key(k),
        settings: HostSettings::default(),
    }
}

pub fn cred(ws: &Workspace, name: &str, user: &str, kind: CredentialKind) -> Credential {
    Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: ws.id,
        name: name.into(),
        username: user.into(),
        domain: None,
        kind,
    }
}

/// Cheap Argon2 parameters for tests.
pub const SMALL_KDF: opnterm_vault::KdfParams = opnterm_vault::KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
