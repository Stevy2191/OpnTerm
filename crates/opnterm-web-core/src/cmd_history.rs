// SPDX-License-Identifier: GPL-3.0-or-later
//! The command history in this browser (#105): kept sealed with the
//! account key, never synced, and the History list's selection.

use opnterm_core::cmd_history::CommandHistory;
use opnterm_proto::B64;
use opnterm_vault::UnlockedVault;
use uuid::Uuid;

/// The history sealed under `id`, as text to keep in the browser.
pub fn seal(h: &CommandHistory, vault: &UnlockedVault, id: Uuid) -> String {
    let json = serde_json::to_string(h).unwrap_or_default();
    let sealed = vault.encrypt_item(id, 0, json.as_bytes());
    serde_json::to_string(&B64(sealed)).unwrap_or_default()
}

/// A history [`seal`] made; one that does not open reads as empty.
pub fn open(vault: &UnlockedVault, id: Uuid, text: &str) -> CommandHistory {
    serde_json::from_str::<B64>(text)
        .ok()
        .and_then(|b| vault.decrypt_item(id, 0, &b.0).ok())
        .and_then(|p| serde_json::from_slice(&p).ok())
        .unwrap_or_default()
}

/// What was kept while the saved copy was still being read: `loaded`, with
/// `meanwhile`'s commands on top (newest stays newest).
pub fn merge(mut loaded: CommandHistory, meanwhile: &CommandHistory) -> CommandHistory {
    for (host, list) in &meanwhile.hosts {
        for e in list.iter().rev() {
            loaded.add(host, &e.command, e.at);
        }
    }
    loaded
}

/// The History list's chosen commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pick {
    pub chosen: Vec<String>,
    /// Where a Shift-click range starts.
    pub anchor: Option<String>,
}

impl Pick {
    /// A click on `command` in `list` (as shown, newest first): alone, or
    /// added and removed with Ctrl/Cmd (`toggle`), or a range from the
    /// last click with Shift (`range`).
    pub fn click(&mut self, list: &[String], command: &str, range: bool, toggle: bool) {
        let at = |c: &str| list.iter().position(|x| x == c);
        if range && let (Some(a), Some(b)) = (self.anchor.as_deref().and_then(at), at(command)) {
            let (lo, hi) = (a.min(b), a.max(b));
            self.chosen = list[lo..=hi].to_vec();
            return;
        }
        if toggle {
            if let Some(i) = self.chosen.iter().position(|c| c == command) {
                self.chosen.remove(i);
            } else {
                self.chosen.push(command.to_string());
            }
        } else {
            self.chosen = vec![command.to_string()];
        }
        self.anchor = Some(command.to_string());
    }

    pub fn has(&self, command: &str) -> bool {
        self.chosen.iter().any(|c| c == command)
    }

    /// The chosen commands in the order they were run (oldest first), for
    /// a snippet: `list` as shown, newest first.
    pub fn in_run_order(&self, list: &[String]) -> Vec<String> {
        list.iter().rev().filter(|c| self.has(c)).cloned().collect()
    }

    /// Drops what `list` no longer has.
    pub fn keep_only(&mut self, list: &[String]) {
        self.chosen.retain(|c| list.contains(c));
        if self.anchor.as_ref().is_some_and(|a| !list.contains(a)) {
            self.anchor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<String> {
        ["d", "c", "b", "a"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn clicks_choose_one_toggle_or_a_range() {
        let l = list();
        let mut p = Pick::default();
        p.click(&l, "c", false, false);
        assert_eq!(p.chosen, ["c"]);
        p.click(&l, "a", true, false);
        assert_eq!(p.chosen, ["c", "b", "a"]);
        p.click(&l, "b", false, true);
        assert_eq!(p.chosen, ["c", "a"]);
        p.click(&l, "d", false, true);
        assert_eq!(p.chosen, ["c", "a", "d"]);
        // A snippet runs them in the order they were run.
        assert_eq!(p.in_run_order(&l), ["a", "c", "d"]);
        p.keep_only(&["a".to_string()]);
        assert_eq!(p.chosen, ["a"]);
        assert_eq!(p.anchor, None);
    }

    #[test]
    fn what_was_kept_meanwhile_goes_on_top() {
        let mut saved = CommandHistory::default();
        saved.add("h", "ls", 1);
        saved.add("h", "df", 2);
        let mut now = CommandHistory::default();
        now.add("h", "uptime", 3);
        now.add("h", "ls", 4);
        let m = merge(saved, &now);
        let l: Vec<_> = m.list("h", "").iter().map(|e| e.command.clone()).collect();
        assert_eq!(l, ["ls", "uptime", "df"]);
    }
}
