// SPDX-License-Identifier: GPL-3.0-or-later
//! Snippets: `{name}` placeholders, the bytes sent, which tabs a send goes
//! to, and their folders.

use std::collections::BTreeMap;

use crate::tabs::{TabId, TabKind, TabStatus, Workbench};

/// A piece of a snippet body.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Var(&'a str),
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The length of a placeholder name at the start of `s`, if one is there
/// and is followed by `}`.
fn name_then_close(s: &str) -> Option<usize> {
    let end = s.find('}')?;
    let name = &s[..end];
    let mut chars = name.chars();
    (chars.next().is_some_and(is_name_start) && chars.all(is_name_char)).then_some(end)
}

/// Splits a body into text and placeholders. Only `{name}` with `name`
/// matching `[A-Za-z_][A-Za-z0-9_-]*` is a placeholder, and `{{name}}` is the
/// literal text `{name}`. Every other brace (JSON, Junos blocks, `${VAR}`)
/// is text.
fn pieces(body: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let (mut i, mut start) = (0, 0);
    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        // `{{name}}`: the literal text `{name}`.
        if bytes.get(i + 1) == Some(&b'{')
            && let Some(n) = name_then_close(&body[i + 2..])
            && bytes.get(i + 2 + n + 1) == Some(&b'}')
        {
            if start < i {
                out.push(Piece::Text(&body[start..i]));
            }
            out.push(Piece::Text(&body[i + 1..i + 2 + n + 1]));
            i += n + 4;
            start = i;
            continue;
        }
        // `${VAR}` is a shell variable, not a placeholder.
        let shell = i > 0 && bytes[i - 1] == b'$';
        if !shell && let Some(n) = name_then_close(&body[i + 1..]) {
            if start < i {
                out.push(Piece::Text(&body[start..i]));
            }
            out.push(Piece::Var(&body[i + 1..i + 1 + n]));
            i += n + 2;
            start = i;
            continue;
        }
        i += 1;
    }
    if start < body.len() {
        out.push(Piece::Text(&body[start..]));
    }
    out
}

/// The placeholder names, each once, in the order they first appear.
pub fn placeholders(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in pieces(body) {
        if let Piece::Var(n) = p
            && !out.iter().any(|o| o == n)
        {
            out.push(n.to_string());
        }
    }
    out
}

/// A placeholder with no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingValue(pub String);

/// The body with placeholders filled in (`{{name}}` becomes `{name}`).
pub fn render(body: &str, values: &BTreeMap<String, String>) -> Result<String, MissingValue> {
    let mut out = String::with_capacity(body.len());
    for p in pieces(body) {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Var(n) => {
                out.push_str(values.get(n).ok_or_else(|| MissingValue(n.to_string()))?)
            }
        }
    }
    Ok(out)
}

/// The bytes typed into the terminal: each line ends in Enter (`\r`),
/// including the last.
pub fn to_wire(text: &str) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let mut out: Vec<u8> = text.replace('\n', "\r").into_bytes();
    if out.last() != Some(&b'\r') {
        out.push(b'\r');
    }
    out
}

/// Where a snippet is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendTarget {
    ThisTab,
    /// The active tab of every pane in the shared keyboard group.
    Shared,
    All,
}

impl SendTarget {
    /// What "Send to" is once the panes sharing the keyboard went from
    /// `was` to `now`.
    /// Turning the shared keyboard on takes snippets with it, turning it
    /// off gives them back to this tab; in between a choice made by hand
    /// stays.
    pub fn with_sharing(self, was: usize, now: usize) -> SendTarget {
        match (was, now) {
            (0, 1..) => SendTarget::Shared,
            (_, 0) if self == SendTarget::Shared => SendTarget::ThisTab,
            _ => self,
        }
    }

    /// Where typing in the active tab goes, for a snippet sent without
    /// the panel's "Send to" (the palette).
    pub fn like_typing(wb: &Workbench) -> SendTarget {
        match wb.active_tab() {
            Some(t) if wb.input_targets(t).len() > 1 => SendTarget::Shared,
            _ => SendTarget::ThisTab,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendPlan {
    pub send_to: Vec<TabId>,
    /// Terminal tabs left out because they are disconnected.
    pub skipped_disconnected: usize,
    /// Ask before sending to more than one tab.
    pub needs_confirm: bool,
}

/// The tabs a send reaches: terminal tabs only (no Files tabs), skipping
/// disconnected ones. `terminal_tabs` says whether a tab has a terminal.
pub fn plan_send(
    wb: &Workbench,
    target: SendTarget,
    terminal_tabs: &dyn Fn(TabId) -> bool,
) -> SendPlan {
    let mut candidates: Vec<TabId> = match target {
        SendTarget::ThisTab => wb.active_tab().into_iter().collect(),
        SendTarget::Shared => wb
            .shared_panes()
            .into_iter()
            .filter_map(|p| wb.pane(p).and_then(|(_, active)| active))
            .collect(),
        SendTarget::All => {
            let mut v: Vec<TabId> = wb.tabs().map(|t| t.id).collect();
            v.sort_by_key(|t| t.0);
            v
        }
    };
    candidates.retain(|id| {
        wb.tab(*id).is_some_and(|t| {
            !matches!(
                t.kind,
                TabKind::Files(_)
                    | TabKind::Tmux(_)
                    | TabKind::Services(_)
                    | TabKind::Docker(_)
                    | TabKind::Editor(_)
                    | TabKind::Choose
                    | TabKind::Dashboard
                    | TabKind::Metrics(_)
                    | TabKind::Discovery
                    | TabKind::Nmap
                    | TabKind::Server
                    | TabKind::Scripts
                    | TabKind::Runs
                    | TabKind::Credentials
                    | TabKind::Settings
            )
        }) && terminal_tabs(*id)
    });
    let (send_to, skipped): (Vec<TabId>, Vec<TabId>) = candidates.into_iter().partition(|id| {
        !matches!(
            wb.tab(*id).map(|t| &t.status),
            Some(TabStatus::Disconnected(_))
        )
    });
    SendPlan {
        needs_confirm: send_to.len() > 1,
        send_to,
        skipped_disconnected: skipped.len(),
    }
}

/// "Sent to 1 tab", "Sent to 3 tabs", "Sent to 2 of 3 tabs (1 disconnected)".
pub fn send_summary(sent: usize, skipped: usize) -> String {
    let tabs = |n: usize| if n == 1 { "tab" } else { "tabs" };
    if skipped == 0 {
        format!("Sent to {sent} {}", tabs(sent))
    } else {
        let total = sent + skipped;
        format!(
            "Sent to {sent} of {total} {} ({skipped} disconnected)",
            tabs(total)
        )
    }
}

/// The first `n` lines of a body, for a snippet card.
pub fn preview_lines(body: &str, n: usize) -> Vec<String> {
    body.lines().take(n).map(str::to_string).collect()
}

/// A folder name as saved: trimmed, with runs of spaces made one, and at
/// most 60 characters. Empty: no folder.
pub fn clean_folder(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(60)
        .collect()
}

/// The folders in use, each once (the same name in another case is the
/// same folder), by name.
pub fn folder_names<'a>(folders: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in folders {
        let f = clean_folder(f);
        if !f.is_empty() && !out.iter().any(|o| o.to_lowercase() == f.to_lowercase()) {
            out.push(f);
        }
    }
    out.sort_by_key(|f| f.to_lowercase());
    out
}

/// Whether `folder` (as saved) is the folder named `name`, case ignored.
pub fn in_folder(folder: &str, name: &str) -> bool {
    clean_folder(folder).to_lowercase() == clean_folder(name).to_lowercase()
}

/// Items grouped by folder for a list: the ones in no folder first (`None`),
/// then each folder by name, each keeping the items' order. Empty groups
/// are left out.
pub fn by_folder<T>(items: Vec<T>, folder: impl Fn(&T) -> &str) -> Vec<(Option<String>, Vec<T>)> {
    let names = folder_names(items.iter().map(&folder));
    let mut groups: Vec<(Option<String>, Vec<T>)> = std::iter::once(None)
        .chain(names.into_iter().map(Some))
        .map(|n| (n, Vec::new()))
        .collect();
    for item in items {
        let f = clean_folder(folder(&item));
        let i = if f.is_empty() {
            0
        } else {
            groups
                .iter()
                .position(|(n, _)| n.as_deref().is_some_and(|n| in_folder(n, &f)))
                .unwrap_or(0)
        };
        groups[i].1.push(item);
    }
    groups.retain(|(_, v)| !v.is_empty());
    groups
}
