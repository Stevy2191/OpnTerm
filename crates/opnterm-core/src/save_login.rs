// SPDX-License-Identifier: GPL-3.0-or-later
//! "Save this login": what the sign-in question offers once a host was
//! signed in to by hand. A host with no saved login works while someone
//! types it, but nothing unattended (a check, a tunnel, a schedule on the
//! server) can sign in to it.

use crate::ids::{CredentialId, FolderId, HostId};
use crate::inherit::folder_chain;
use crate::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Protocol, Workspace,
};
use crate::secret::Secret;

/// Where a typed login is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SaveFor {
    /// Used for this connection only.
    #[default]
    Nothing,
    Host,
    /// On the host's folder, for every host in it without its own.
    Folder,
}

/// What the sign-in question of a host offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveOffer {
    pub host: HostId,
    /// Its folder, when the login can be saved there too.
    pub folder: Option<String>,
    /// The choice to start from.
    pub start: SaveFor,
}

impl SaveOffer {
    /// The choices, in order, with their labels.
    pub fn choices(&self) -> Vec<(SaveFor, String)> {
        let mut v = vec![(SaveFor::Host, "This host".to_string())];
        if let Some(f) = &self.folder {
            v.push((SaveFor::Folder, format!("All of {f}")));
        }
        v.push((SaveFor::Nothing, "Don\u{2019}t save".to_string()));
        v
    }
}

/// A login that worked, to be saved.
#[derive(Clone, Debug)]
pub struct TypedLogin {
    pub host: HostId,
    pub save: SaveFor,
    pub username: String,
    pub password: Secret,
}

/// The record a login was put in.
#[derive(Clone, Debug, PartialEq)]
pub enum Changed {
    Host(Box<Host>),
    Folder(Box<Folder>),
}

/// Whether nothing above `host` says how to sign in.
fn nothing_above(folders: &[Folder], folder: Option<FolderId>, ws: &Workspace) -> bool {
    let unset = |s: &HostSettings| s.credential == CredentialChoice::Inherit;
    folder_chain(folders, folder)
        .iter()
        .all(|f| unset(&f.defaults))
        && unset(&ws.defaults)
}

/// What to offer when `host` asks for its login; `None` for a host that is
/// not saved, or whose login is a shared credential with its own page.
pub fn offer(
    host: HostId,
    hosts: &[Host],
    folders: &[Folder],
    ws: &Workspace,
) -> Option<SaveOffer> {
    let h = hosts.iter().find(|h| h.id == host)?;
    if !matches!(h.protocol, Protocol::Ssh | Protocol::WinRm) {
        return None;
    }
    let (start, folder) = match &h.settings.credential {
        CredentialChoice::Saved(_) => return None,
        // Set to ask each time, on purpose.
        CredentialChoice::Own(c) if c.kind == CredentialKind::AskEveryTime => {
            (SaveFor::Nothing, None)
        }
        CredentialChoice::Own(_) => (SaveFor::Host, None),
        CredentialChoice::Inherit if nothing_above(folders, h.folder, ws) => (
            SaveFor::Host,
            folders
                .iter()
                .find(|f| Some(f.id) == h.folder)
                .map(|f| f.name.clone()),
        ),
        CredentialChoice::Inherit => (SaveFor::Nothing, None),
    };
    Some(SaveOffer {
        host,
        folder,
        start,
    })
}

/// The host or folder with `login` in it; `None` when there is nothing to
/// save, or it is gone.
pub fn with_login(login: &TypedLogin, hosts: &[Host], folders: &[Folder]) -> Option<Changed> {
    let h = hosts.iter().find(|h| h.id == login.host)?;
    let credential = |name: &str| {
        CredentialChoice::Own(Box::new(Credential {
            id: CredentialId::new(),
            workspace: h.workspace,
            name: name.to_string(),
            username: login.username.clone(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: login.password.clone(),
            },
            notes: String::new(),
        }))
    };
    match login.save {
        SaveFor::Nothing => None,
        SaveFor::Host => {
            let mut h = h.clone();
            h.settings.credential = credential("Just this host");
            Some(Changed::Host(Box::new(h)))
        }
        SaveFor::Folder => {
            let mut f = folders.iter().find(|f| Some(f.id) == h.folder)?.clone();
            f.defaults.credential = credential(&f.name);
            Some(Changed::Folder(Box::new(f)))
        }
    }
}
