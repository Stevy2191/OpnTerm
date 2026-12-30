// SPDX-License-Identifier: GPL-3.0-or-later
//! The Commands panel beside the terminals (the apps' and the web
//! client's): snippets, scripts and command history behind one search box.
//! What a search finds, the pinned snippets on top, and what a row says.

use crate::ids::SnippetId;
use crate::model::Snippet;
use crate::run_history::LastRun;
use crate::scripts::{Script, parameters};

/// The panel's name, on its button and header.
pub const TITLE: &str = "Commands";

/// Which list the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelTab {
    #[default]
    Snippets,
    Scripts,
    History,
}

impl PanelTab {
    pub const ALL: [PanelTab; 3] = [PanelTab::Snippets, PanelTab::Scripts, PanelTab::History];

    pub fn search_hint(self) -> &'static str {
        match self {
            PanelTab::Snippets => "Search snippets",
            PanelTab::Scripts => "Search scripts",
            PanelTab::History => "Search history",
        }
    }

    /// Its name, with how many a search found there.
    pub fn label(self, name: &str, found: Option<usize>) -> String {
        match found {
            Some(n) => format!("{name} {n}"),
            None => name.to_string(),
        }
    }
}

/// Every word of `query` is in one of `texts`, in any case.
fn has_words(query: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|w| texts.iter().any(|t| t.contains(w)))
}

/// A snippet is found by its name, its text and its folder.
pub fn snippet_matches(s: &Snippet, query: &str) -> bool {
    has_words(query, &[&s.name, &s.body, &s.folder])
}

/// A script is found by its name, description, file name and kind.
pub fn script_matches(s: &Script, query: &str) -> bool {
    has_words(
        query,
        &[&s.name, &s.description, &s.file_name, s.kind.label()],
    )
}

/// `shown` split into the pinned ones (in the order they were pinned) and
/// the rest.
pub fn pinned_first<'a>(
    shown: Vec<&'a Snippet>,
    pins: &[SnippetId],
) -> (Vec<&'a Snippet>, Vec<&'a Snippet>) {
    let pinned = pins
        .iter()
        .filter_map(|p| shown.iter().find(|s| s.id == *p).copied())
        .collect();
    let rest = shown
        .into_iter()
        .filter(|s| !pins.contains(&s.id))
        .collect();
    (pinned, rest)
}

/// Pins `id`, or takes the pin off.
pub fn toggle_pin(pins: &mut Vec<SnippetId>, id: SnippetId) {
    match pins.iter().position(|p| *p == id) {
        Some(i) => {
            pins.remove(i);
        }
        None => pins.push(id),
    }
}

/// The line under a snippet's name: its text on one line.
pub fn snippet_line(s: &Snippet) -> String {
    s.body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The line under a script's name: "Bash · asks for days · last run 2 h
/// ago, 6 hosts ok". `ago`: how long ago a time was, in words.
pub fn script_line(s: &Script, last: &[LastRun], ago: impl Fn(i64) -> String) -> String {
    let mut parts = vec![s.kind.label().to_string()];
    let asks: Vec<String> = parameters(s).into_iter().map(|p| p.name).collect();
    if !asks.is_empty() {
        parts.push(format!("asks for {}", asks.join(", ")));
    }
    if let Some(newest) = last.first() {
        let bad = last.iter().filter(|l| !l.ok && !l.live).count();
        let how = match (last.iter().any(|l| l.live), bad, last.len()) {
            (true, ..) => "running".to_string(),
            (_, 0, 1) => "ok".to_string(),
            (_, 0, n) => format!("{n} hosts ok"),
            (_, _, 1) => newest.text.clone(),
            (_, b, n) => format!("{b} of {n} hosts failed"),
        };
        parts.push(format!("last run {}, {how}", ago(newest.at_ms)));
    }
    parts.join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ScriptId, WorkspaceId};
    use crate::scripts::ScriptKind;

    fn snippet(name: &str, body: &str, folder: &str) -> Snippet {
        serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::new_v4(),
            "workspace": uuid::Uuid::new_v4(),
            "name": name,
            "body": body,
            "folder": folder,
            "order_key": "a0",
        }))
        .unwrap()
    }

    #[test]
    fn search_takes_words_in_any_field() {
        let s = snippet("List VMs", "qm list\n", "Proxmox");
        for q in ["", "vms", "QM", "prox list", "  list  "] {
            assert!(snippet_matches(&s, q), "{q}");
        }
        assert!(!snippet_matches(&s, "vms cisco"));
    }

    #[test]
    fn pins_go_first_in_their_order() {
        let (a, b, c) = (
            snippet("a", "1", ""),
            snippet("b", "2", ""),
            snippet("c", "3", ""),
        );
        let mut pins = Vec::new();
        toggle_pin(&mut pins, c.id);
        toggle_pin(&mut pins, a.id);
        let (top, rest) = pinned_first(vec![&a, &b, &c], &pins);
        assert_eq!(top, vec![&c, &a]);
        assert_eq!(rest, vec![&b]);
        toggle_pin(&mut pins, c.id);
        assert_eq!(pins, vec![a.id]);
    }

    #[test]
    fn rows_say_what_they_do() {
        assert_eq!(
            snippet_line(&snippet("u", "apt update\n\n  apt upgrade\n", "")),
            "apt update; apt upgrade"
        );
        let s = Script {
            id: ScriptId(uuid::Uuid::new_v4()),
            workspace: WorkspaceId(uuid::Uuid::new_v4()),
            name: "Clean".into(),
            description: String::new(),
            kind: ScriptKind::Shell,
            file_name: "clean.sh".into(),
            body: "echo hi".into(),
            encoding: Default::default(),
            profile: None,
        };
        let kind = s.kind.label();
        let ago = |_: i64| "2 h ago".to_string();
        assert_eq!(script_line(&s, &[], ago), kind);
        let run = |ok| LastRun {
            host: None,
            name: "web".into(),
            text: if ok { "ok" } else { "exit 1" }.into(),
            ok,
            live: false,
            at_ms: 1,
        };
        let line = |l: &[LastRun]| script_line(&s, l, ago);
        assert_eq!(
            line(&[run(true)]),
            format!("{kind} \u{b7} last run 2 h ago, ok")
        );
        assert_eq!(
            line(&[run(false)]),
            format!("{kind} \u{b7} last run 2 h ago, exit 1")
        );
        assert_eq!(
            line(&[run(true), run(false)]),
            format!("{kind} \u{b7} last run 2 h ago, 1 of 2 hosts failed")
        );
        assert!(script_matches(&s, "clean"));
    }
}
