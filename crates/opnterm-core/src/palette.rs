// SPDX-License-Identifier: GPL-3.0-or-later
//! The command palette's search, shared by the apps and the web page: one
//! box over open tabs, hosts, snippets, pages and actions. Each client
//! makes the entries with its own targets.

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An open tab: shows it.
    Tab,
    /// A host: connects.
    Host,
    /// A snippet: runs it in the terminal shown.
    Snippet,
    /// A page or a Settings section: opens it.
    Page,
    /// New host, Lock, Import SSH config...
    Action,
    /// A shell on this computer (a new pane's picker).
    Local,
    /// A recent quick-connect target: connects.
    Recent,
    /// The typed address: quick-connects.
    Connect,
}

impl Kind {
    /// The small label beside an entry.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Tab => "Tab",
            Kind::Host => "Host",
            Kind::Snippet => "Snippet",
            Kind::Page => "Go to",
            Kind::Action => "Action",
            Kind::Local => "Local",
            Kind::Recent => "Recent",
            Kind::Connect => "Connect",
        }
    }
}

/// One line of the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<T> {
    pub kind: Kind,
    pub title: String,
    /// The second, muted part: a host's place and address, a snippet's
    /// command, a page's section.
    pub detail: String,
    pub target: T,
}

/// How well `word` matches `title` (0 best), or `None`.
fn rank_word(title: &str, detail: &str, word: &str) -> Option<u8> {
    if title.starts_with(word) {
        return Some(0);
    }
    let word_start = title.match_indices(word).any(|(i, _)| {
        !title[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    });
    if word_start {
        return Some(1);
    }
    if title.contains(word) {
        return Some(2);
    }
    detail.contains(word).then_some(3)
}

/// The entries that match `query` (every word, any case, in the title or
/// the detail), best first, at most `max`. An empty query: the first
/// `max` in the given order.
pub fn search<'a, T>(entries: &'a [Entry<T>], query: &str, max: usize) -> Vec<&'a Entry<T>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return entries.iter().take(max).collect();
    }
    let mut found: Vec<(u8, usize, &Entry<T>)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let (title, detail) = (e.title.to_lowercase(), e.detail.to_lowercase());
            let mut best = u8::MAX;
            for w in &words {
                best = best.min(rank_word(&title, &detail, w)?);
            }
            // The whole query at the title's start beats any one word.
            let whole = title.starts_with(&words.join(" "));
            Some((if whole { 0 } else { best }, i, e))
        })
        .collect();
    found.sort_by_key(|(rank, i, _)| (*rank, *i));
    found.into_iter().take(max).map(|(_, _, e)| e).collect()
}
