// SPDX-License-Identifier: GPL-3.0-or-later
//! An account's run history on one device (#108), without I/O.
//!
//! The server keeps the account's entries end-to-end encrypted. An
//! [`AccountHistory`] is this device's copy: the entries it has loaded,
//! newest first, plus what it still has to send (new or changed runs,
//! deletes, a clear). The app takes [`AccountHistory::outgoing`], sends it,
//! and reports back with [`AccountHistory::sent`]; pages it reads go in
//! with [`AccountHistory::merge_newest`] and [`AccountHistory::merge_older`].
//! Filters and search run here, over what is loaded ([`RunFilter`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::run_history::{CUT_MARK, LocalHistory, Outcome, RunEntry, RunKind, trim_log};

/// Entries kept on the device between runs of the app.
pub const CACHE_RUNS: usize = 500;
/// The most log kept on the device over every cached entry.
pub const CACHE_LOG: usize = 20 * 1024 * 1024;

/// The newest-first order of the server: start time, then id.
fn key(r: &RunEntry) -> (i64, Uuid) {
    (r.started_ms, r.id)
}

fn sort(runs: &mut [RunEntry]) {
    runs.sort_by_key(|r| std::cmp::Reverse(key(r)));
}

/// Cuts `run`'s logs (and then its file lists and errors) until its JSON is
/// at most `max` bytes. `None` when even that is too big.
pub fn fit(run: &RunEntry, max: usize) -> Option<(RunEntry, Vec<u8>)> {
    let mut run = run.clone();
    loop {
        let json = serde_json::to_vec(&run).ok()?;
        if json.len() <= max {
            return Some((run, json));
        }
        let over = json.len() - max;
        // The longest log loses what is over (plus room for the mark).
        if let Some(t) = run
            .targets
            .iter_mut()
            .filter(|t| t.log.len() > CUT_MARK.len() * 2)
            .max_by_key(|t| t.log.len())
        {
            let keep = t.log.len().saturating_sub(over + CUT_MARK.len() + 64);
            trim_log(&mut t.log, keep.max(CUT_MARK.len()));
            continue;
        }
        if let Some(t) = run.targets.iter_mut().find(|t| !t.files.is_empty()) {
            t.files.clear();
            continue;
        }
        if let Some(t) = run
            .targets
            .iter_mut()
            .find(|t| t.error.as_ref().is_some_and(|e| e.len() > 200))
        {
            if let Some(e) = &mut t.error {
                let mut cut = 200;
                while !e.is_char_boundary(cut) {
                    cut -= 1;
                }
                e.truncate(cut);
            }
            continue;
        }
        return None;
    }
}

/// What the device still has to send, oldest change last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    /// Delete every entry of the account first.
    pub clear: bool,
    pub deletes: Vec<Uuid>,
    /// Entries to store, as they are now.
    pub uploads: Vec<RunEntry>,
}

impl Outgoing {
    pub fn is_empty(&self) -> bool {
        !self.clear && self.deletes.is_empty() && self.uploads.is_empty()
    }
}

/// What went through of an [`Outgoing`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    pub cleared: bool,
    pub deleted: Vec<Uuid>,
    /// Entries stored, as they were sent.
    pub uploaded: Vec<RunEntry>,
    /// Entries the server will never take (too big even cut down): they
    /// stay on the device and are not sent again.
    pub refused: Vec<Uuid>,
}

/// An account's run history on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHistory {
    /// Newest first.
    pub runs: Vec<RunEntry>,
    /// Ids of runs to send (as they are in `runs`).
    #[serde(default)]
    pub outbox: Vec<Uuid>,
    #[serde(default)]
    pub deletes: Vec<Uuid>,
    /// "Clear run history" was pressed and not yet sent.
    #[serde(default)]
    pub clear: bool,
    /// This device's own history from before #108 was sent (once).
    #[serde(default)]
    pub backfilled: bool,
    /// The server has entries older than the oldest in `runs`.
    #[serde(default)]
    pub more_on_server: bool,
    /// Runs the server refused (too big): kept here, never sent again.
    #[serde(default)]
    pub refused: Vec<Uuid>,
}

impl AccountHistory {
    /// A run started or changed on this device: kept, and sent next.
    pub fn record(&mut self, run: RunEntry) {
        let id = run.id;
        self.upsert(run);
        self.deletes.retain(|d| *d != id);
        if !self.outbox.contains(&id) && !self.refused.contains(&id) {
            self.outbox.push(id);
        }
    }

    fn upsert(&mut self, run: RunEntry) {
        match self.runs.iter().position(|r| r.id == run.id) {
            Some(i) => self.runs[i] = run,
            None => self.runs.push(run),
        }
        sort(&mut self.runs);
    }

    pub fn get(&self, id: Uuid) -> Option<&RunEntry> {
        self.runs.iter().find(|r| r.id == id)
    }

    /// Deletes one entry here and, next, on the server.
    pub fn delete(&mut self, id: Uuid) {
        self.runs.retain(|r| r.id != id);
        self.outbox.retain(|o| *o != id);
        self.refused.retain(|o| *o != id);
        if !self.deletes.contains(&id) {
            self.deletes.push(id);
        }
    }

    /// "Clear run history": every entry, here and on the server.
    pub fn clear_all(&mut self) {
        self.runs.clear();
        self.outbox.clear();
        self.deletes.clear();
        self.refused.clear();
        self.more_on_server = false;
        self.clear = true;
    }

    /// What to send now.
    pub fn outgoing(&self) -> Outgoing {
        Outgoing {
            clear: self.clear,
            deletes: self.deletes.clone(),
            uploads: self
                .outbox
                .iter()
                .filter_map(|id| self.get(*id).cloned())
                .collect(),
        }
    }

    /// Notes what went through. An entry that changed while it was being
    /// sent stays in the outbox, so its newer state goes next time.
    pub fn sent(&mut self, s: &Sent) {
        if s.cleared {
            self.clear = false;
        }
        self.deletes.retain(|d| !s.deleted.contains(d));
        for up in &s.uploaded {
            if self.get(up.id) == Some(up) || self.get(up.id).is_none() {
                self.outbox.retain(|o| *o != up.id);
            }
        }
        for id in &s.refused {
            self.outbox.retain(|o| o != id);
            if !self.refused.contains(id) {
                self.refused.push(*id);
            }
        }
    }

    /// The account's newest entries, as the server gave them (`more`:
    /// older ones remain). What this device has not sent yet wins; an
    /// entry gone from the server within the page's span was deleted
    /// elsewhere and goes here too.
    pub fn merge_newest(&mut self, page: Vec<RunEntry>, more: bool) {
        if self.clear {
            // A clear not yet sent: what the server has now is going.
            return;
        }
        let ids: BTreeSet<Uuid> = page.iter().map(|r| r.id).collect();
        let oldest = page.iter().map(key).min();
        let keep_local = |r: &RunEntry| {
            self.outbox.contains(&r.id) || self.refused.contains(&r.id) || ids.contains(&r.id)
        };
        let gone: Vec<Uuid> = self
            .runs
            .iter()
            .filter(|r| !keep_local(r))
            .filter(|r| match oldest {
                // Within what the page covers.
                Some(o) if more => key(r) >= o,
                _ => true,
            })
            .map(|r| r.id)
            .collect();
        self.runs.retain(|r| !gone.contains(&r.id));
        let older_loaded = oldest.is_some_and(|o| self.runs.iter().any(|r| key(r) < o));
        self.take_page(page);
        if !older_loaded {
            self.more_on_server = more;
        }
    }

    /// An older page ("Load more").
    pub fn merge_older(&mut self, page: Vec<RunEntry>, more: bool) {
        if self.clear {
            return;
        }
        self.take_page(page);
        self.more_on_server = more;
    }

    fn take_page(&mut self, page: Vec<RunEntry>) {
        for r in page {
            if self.outbox.contains(&r.id) || self.deletes.contains(&r.id) {
                continue;
            }
            self.upsert(r);
        }
    }

    /// Where "Load more" carries on: the oldest entry loaded.
    pub fn cursor(&self) -> Option<(i64, Uuid)> {
        self.runs.last().map(key)
    }

    /// Sends this device's own runs from before #108 (once): those of
    /// `local` that `mine` says belong to this account.
    pub fn backfill(&mut self, local: &LocalHistory, mine: impl Fn(&RunEntry) -> bool) {
        if self.backfilled {
            return;
        }
        for r in local.runs.iter().filter(|r| mine(r)) {
            if self.get(r.id).is_none() {
                self.record(r.clone());
            }
        }
        self.backfilled = true;
    }

    /// Reads a saved copy; a damaged one reads as empty. This device's runs
    /// (`device`) still going when the app stopped read as cancelled, and
    /// are sent again so the other devices see them end.
    pub fn from_json(text: &str, device: &str) -> AccountHistory {
        let mut h: AccountHistory = serde_json::from_str(text).unwrap_or_default();
        let mut ended = Vec::new();
        for r in h.runs.iter_mut().filter(|r| r.device == device) {
            if r.ended_ms.is_none() {
                let end = r
                    .targets
                    .iter()
                    .filter_map(|t| t.ended_ms.or(t.started_ms))
                    .max()
                    .unwrap_or(r.started_ms);
                for t in &mut r.targets {
                    if !t.state.over() {
                        t.error = Some("The app closed during the run.".into());
                    }
                    t.cancel(end);
                }
                r.ended_ms = Some(end);
                ended.push(r.id);
            }
        }
        for id in ended {
            if !h.outbox.contains(&id) {
                h.outbox.push(id);
            }
        }
        sort(&mut h.runs);
        h
    }

    /// The copy to save: at most [`CACHE_RUNS`] entries and [`CACHE_LOG`]
    /// of logs, never dropping one still to be sent.
    pub fn to_json(&self) -> String {
        let mut h = self.clone();
        let mut kept = 0usize;
        h.runs.retain(|r| {
            let keep = kept < CACHE_RUNS || h.outbox.contains(&r.id);
            kept += 1;
            keep
        });
        let mut total: usize = h.runs.iter().map(RunEntry::log_bytes).sum();
        for r in h.runs.iter_mut().rev() {
            if total <= CACHE_LOG {
                break;
            }
            if h.outbox.contains(&r.id) {
                continue;
            }
            for t in &mut r.targets {
                if t.log.len() > CUT_MARK.len() {
                    total -= t.log.len();
                    t.log = CUT_MARK.to_string();
                    total += t.log.len();
                }
            }
        }
        // Older ones dropped: the server still has them.
        if h.runs.len() < self.runs.len() {
            h.more_on_server = true;
        }
        serde_json::to_string(&h).unwrap_or_else(|_| "{\"runs\":[]}".into())
    }
}

/// Which runs to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunFilter {
    /// A host's name, as in the runs' targets.
    pub host: Option<String>,
    pub device: Option<String>,
    pub kind: Option<RunKind>,
    /// Failed or partly failed runs only.
    pub failed_only: bool,
    /// Words to find (any case) in the title, detail, device, hosts,
    /// errors and output.
    pub search: String,
}

impl RunFilter {
    pub fn is_empty(&self) -> bool {
        self == &RunFilter::default()
    }

    pub fn matches(&self, r: &RunEntry) -> bool {
        if let Some(h) = &self.host
            && !r.targets.iter().any(|t| &t.name == h)
        {
            return false;
        }
        if let Some(d) = &self.device
            && &r.device != d
        {
            return false;
        }
        if self.kind.is_some_and(|k| k != r.kind) {
            return false;
        }
        if self.failed_only && !matches!(r.outcome(), Outcome::Failed | Outcome::Partial) {
            return false;
        }
        let words: Vec<String> = self
            .search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        if words.is_empty() {
            return true;
        }
        let mut text = format!("{}\n{}\n{}", r.title, r.detail, r.device);
        for t in &r.targets {
            text.push('\n');
            text.push_str(&t.name);
            if let Some(e) = &t.error {
                text.push('\n');
                text.push_str(e);
            }
            text.push('\n');
            text.push_str(&t.log);
        }
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    }

    /// The runs that match, in order.
    pub fn apply<'a>(&self, runs: impl IntoIterator<Item = &'a RunEntry>) -> Vec<&'a RunEntry> {
        runs.into_iter().filter(|r| self.matches(r)).collect()
    }
}

/// What the filters offer: the hosts, devices and kinds in `runs`, sorted.
pub fn choices<'a>(
    runs: impl IntoIterator<Item = &'a RunEntry>,
) -> (Vec<String>, Vec<String>, Vec<RunKind>) {
    let mut hosts = BTreeSet::new();
    let mut devices = BTreeSet::new();
    let mut kinds = Vec::new();
    for r in runs {
        for t in &r.targets {
            hosts.insert(t.name.clone());
        }
        if !r.device.is_empty() {
            devices.insert(r.device.clone());
        }
        if !kinds.contains(&r.kind) {
            kinds.push(r.kind);
        }
    }
    kinds.sort_by_key(|k| k.label());
    (
        hosts.into_iter().collect(),
        devices.into_iter().collect(),
        kinds,
    )
}

/// Runs from several sources (the account's, the server's scheduled
/// runs, this device's own) as one list, newest first, each id once.
pub fn merged<'a>(lists: &[&'a [RunEntry]]) -> Vec<&'a RunEntry> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<&RunEntry> = Vec::new();
    for list in lists {
        for r in list.iter() {
            if seen.insert(r.id) {
                out.push(r);
            }
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(key(r)));
    out
}
