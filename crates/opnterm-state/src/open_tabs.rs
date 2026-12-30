// SPDX-License-Identifier: GPL-3.0-or-later
//! The tabs and panes the window had open, to bring back at the next start
//! ("On start, open: Where I left off", #147). One file on this device,
//! never synced. Which hosts and how the panes lie is plain (ids only);
//! names, tmux sessions and commands are sealed with their workspace's
//! vault, so nothing of a locked workspace can be read.

use std::path::{Path, PathBuf};

use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::tabs::{SavedLayout, TabColor};
use opnterm_proto::B64;
use opnterm_vault::UnlockedVault;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

/// Bumped if the sealed layout changes.
const VERSION: u64 = 1;

/// What an open tab shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenKind {
    Dashboard,
    /// A shell on this computer, with the name the user gave its tab.
    Local {
        given: Option<String>,
    },
    /// A saved host's terminal; `sealed`: its [`HostDetails`].
    Host {
        workspace: WorkspaceId,
        host: HostId,
        sealed: Option<B64>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenTab {
    pub kind: OpenKind,
    #[serde(default)]
    pub color: Option<TabColor>,
}

impl OpenTab {
    /// The workspace that must be unlocked to bring it back.
    pub fn workspace(&self) -> Option<WorkspaceId> {
        match &self.kind {
            OpenKind::Host { workspace, .. } => Some(*workspace),
            _ => None,
        }
    }
}

/// What a host's tab had, for its unlocked workspace only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostDetails {
    /// The name the user gave the tab.
    pub given: Option<String>,
    /// The tmux session it was attached to.
    pub tmux: Option<String>,
    /// What it ran instead of the login shell, and its title.
    pub run: Option<(String, String)>,
    pub plain: bool,
    /// Its session on the server: attached to again while it runs.
    pub server: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenTabs {
    pub tabs: Vec<OpenTab>,
    pub layout: SavedLayout,
}

impl OpenTabs {
    /// Adds a tab that was not brought back yet (its workspace is still
    /// locked), so it is there at the next start.
    pub fn keep(&mut self, tab: OpenTab) {
        fn first(l: &mut SavedLayout) -> &mut Vec<usize> {
            match l {
                SavedLayout::Pane { tabs, .. } => tabs,
                SavedLayout::Split { a, .. } => first(a),
            }
        }
        first(&mut self.layout).push(self.tabs.len());
        self.tabs.push(tab);
    }
}

fn item_id(ws: WorkspaceId) -> Uuid {
    Uuid::new_v5(&ws.0, b"opnterm open tabs v1")
}

pub(crate) fn seal(vault: &UnlockedVault, ws: WorkspaceId, tab: &HostDetails) -> B64 {
    let json = Zeroizing::new(serde_json::to_vec(tab).unwrap_or_default());
    B64(vault.encrypt_item(item_id(ws), VERSION, &json))
}

pub(crate) fn open(vault: &UnlockedVault, ws: WorkspaceId, sealed: &B64) -> Option<HostDetails> {
    let json = Zeroizing::new(vault.decrypt_item(item_id(ws), VERSION, &sealed.0).ok()?);
    serde_json::from_slice(&json).ok()
}

/// Where the list is kept.
pub fn file() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join("open-tabs.json"))
}

/// The list at `path`; `None` when there is none, or it is damaged.
pub fn load(path: &Path) -> Option<OpenTabs> {
    let t: OpenTabs = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (!t.tabs.is_empty()).then_some(t)
}

/// Keeps `tabs` at `path`.
pub fn save(path: &Path, tabs: &OpenTabs) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_vec(tabs)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KDF: opnterm_vault::KdfParams = opnterm_vault::KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    fn details() -> HostDetails {
        HostDetails {
            given: Some("Core switch".into()),
            tmux: Some("main".into()),
            ..HostDetails::default()
        }
    }

    #[test]
    fn details_open_only_with_their_workspace() {
        let (vault, _, _) = opnterm_vault::create_vault("a long password here", KDF).unwrap();
        let (other, _, _) = opnterm_vault::create_vault("another password here", KDF).unwrap();
        let (a, b) = (WorkspaceId(Uuid::new_v4()), WorkspaceId(Uuid::new_v4()));
        let s = seal(&vault, a, &details());
        assert!(!s.0.windows(4).any(|w| w == b"Core"));
        assert_eq!(open(&vault, a, &s), Some(details()));
        assert_eq!(open(&vault, b, &s), None);
        assert_eq!(open(&other, a, &s), None);
        assert_eq!(open(&vault, a, &B64(b"junk".to_vec())), None);
    }

    #[test]
    fn list_round_trips_and_keeps_waiting_tabs() {
        let tab = |given: &str| OpenTab {
            kind: OpenKind::Local {
                given: Some(given.into()),
            },
            color: Some(TabColor::Red),
        };
        let pane = |tabs: Vec<usize>, focused| {
            Box::new(SavedLayout::Pane {
                active: tabs.first().copied(),
                tabs,
                focused,
            })
        };
        let mut t = OpenTabs {
            tabs: vec![tab("a"), tab("b")],
            layout: SavedLayout::Split {
                dir: opnterm_core::tabs::SplitDir::Horizontal,
                ratio: 0.3,
                a: pane(vec![0], false),
                b: pane(vec![1], true),
            },
        };
        t.keep(OpenTab {
            kind: OpenKind::Host {
                workspace: WorkspaceId(Uuid::new_v4()),
                host: HostId(Uuid::new_v4()),
                sealed: None,
            },
            color: None,
        });
        let SavedLayout::Split { a, .. } = &t.layout else {
            panic!()
        };
        assert_eq!(**a, *pane(vec![0, 2], false));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("open-tabs.json");
        save(&p, &t).unwrap();
        assert_eq!(load(&p), Some(t));
        std::fs::write(&p, "{").unwrap();
        assert_eq!(load(&p), None);
    }
}
