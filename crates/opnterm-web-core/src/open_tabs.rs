// SPDX-License-Identifier: GPL-3.0-or-later
//! The tabs and splits a page had open, to offer again after it was
//! refreshed (#150). Kept for the browser tab only, sealed with the account
//! key: names and commands are in it.

use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::tabs::{SavedLayout, TabColor};
use opnterm_proto::B64;
use opnterm_vault::UnlockedVault;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    Terminal,
    Files,
    Services,
    Docker,
    Tmux,
    /// The editor of [`SavedTab::file`] (#157).
    Editor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub workspace: WorkspaceId,
    pub host: HostId,
    pub title: String,
    pub tool: Tool,
    /// The tmux session it was attached to.
    pub tmux: Option<String>,
    /// What it ran instead of the login shell.
    pub run: Option<String>,
    /// Its session on the server: attached to again while it runs.
    pub server: Option<Uuid>,
    /// The server file it edits.
    #[serde(default)]
    pub file: Option<String>,
    /// The host tab it is a tool of, by its place in the list.
    pub parent: Option<usize>,
    /// The name the user gave it.
    #[serde(default)]
    pub given: Option<String>,
    /// The color the user marked it with.
    #[serde(default)]
    pub color: Option<TabColor>,
}

impl SavedTab {
    fn name(&self) -> &str {
        self.given.as_deref().unwrap_or(&self.title)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTabs {
    pub tabs: Vec<SavedTab>,
    pub layout: SavedLayout,
}

/// `s` sealed under `id`, as text to keep in the browser.
pub fn seal(s: &SavedTabs, vault: &UnlockedVault, id: Uuid) -> Option<String> {
    let json = serde_json::to_vec(s).ok()?;
    serde_json::to_string(&B64(vault.encrypt_item(id, 0, &json))).ok()
}

/// What [`seal`] made; `None` for another account's, or a damaged one.
pub fn open(vault: &UnlockedVault, id: Uuid, text: &str) -> Option<SavedTabs> {
    let b: B64 = serde_json::from_str(text).ok()?;
    let plain = vault.decrypt_item(id, 0, &b.0).ok()?;
    serde_json::from_slice(&plain).ok()
}

/// How many tabs the offer names.
const NAMED: usize = 4;

/// "You had 3 tabs open: web-1, db-1 (Files) and core-sw."
pub fn offer(tabs: &[&SavedTab]) -> String {
    let names: Vec<String> = tabs
        .iter()
        .take(NAMED)
        .map(|t| match t.tool {
            Tool::Terminal | Tool::Tmux | Tool::Editor => t.name().to_string(),
            Tool::Files => format!("{} (Files)", t.name()),
            Tool::Services => format!("{} (Services)", t.name()),
            Tool::Docker => format!("{} (Docker)", t.name()),
        })
        .collect();
    let list = match (names.as_slice(), tabs.len()) {
        (n, all) if all > n.len() => format!("{} and {} more", n.join(", "), all - n.len()),
        ([n], _) => n.clone(),
        ([n @ .., last], _) => format!("{} and {last}", n.join(", ")),
        ([], _) => String::new(),
    };
    match tabs.len() {
        1 => format!("You had 1 tab open: {list}."),
        n => format!("You had {n} tabs open: {list}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> UnlockedVault {
        let kdf = opnterm_vault::KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        };
        opnterm_vault::create_server_vault("pw", kdf).unwrap().0
    }

    fn tab(title: &str, tool: Tool) -> SavedTab {
        SavedTab {
            workspace: WorkspaceId::new(),
            host: HostId::new(),
            title: title.into(),
            tool,
            tmux: None,
            run: None,
            server: None,
            file: None,
            parent: None,
            given: None,
            color: None,
        }
    }

    fn saved() -> SavedTabs {
        SavedTabs {
            tabs: vec![tab("web-1", Tool::Terminal)],
            layout: SavedLayout::Pane {
                tabs: vec![0],
                active: Some(0),
                focused: true,
            },
        }
    }

    #[test]
    fn only_the_same_account_reads_it() {
        let id = Uuid::from_u128(7);
        let mine = vault();
        let tabs = saved();
        let text = seal(&tabs, &mine, id).unwrap();
        assert!(!text.contains("web-1"));
        assert_eq!(open(&mine, id, &text), Some(tabs));
        assert_eq!(open(&vault(), id, &text), None);
        assert_eq!(open(&mine, id, "nonsense"), None);
    }

    #[test]
    fn the_offer_names_the_tabs() {
        let t: Vec<_> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|n| tab(n, Tool::Terminal))
            .collect();
        let f = tab("db", Tool::Files);
        let all: Vec<&SavedTab> = t.iter().collect();
        assert_eq!(offer(&all[..1]), "You had 1 tab open: a.");
        let named = SavedTab {
            given: Some("logs".into()),
            ..tab("a", Tool::Terminal)
        };
        assert_eq!(offer(&[&named]), "You had 1 tab open: logs.");
        assert_eq!(
            offer(&[&t[0], &f]),
            "You had 2 tabs open: a and db (Files)."
        );
        assert_eq!(offer(&all[..4]), "You had 4 tabs open: a, b, c and d.");
        assert_eq!(offer(&all), "You had 6 tabs open: a, b, c, d and 2 more.");
    }
}
