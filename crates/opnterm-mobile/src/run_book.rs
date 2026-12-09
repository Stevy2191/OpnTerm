// SPDX-License-Identifier: GPL-3.0-or-later
//! The run history of server accounts on the phone (#108).
//!
//! Every run is kept on the phone ([`crate::runs`]); a run on a host of a
//! server workspace also goes in that account's book, which is sent,
//! end-to-end encrypted, to the account's server and read back from it, so
//! the account's other devices see it. Runs on Local workspace hosts never
//! leave the phone. Books are sent and read with each sync round (every
//! minute while the app is unlocked, and when the user syncs); the first
//! time, the phone's older runs of the account go too. A server that
//! predates run history answers 404: its account's runs then stay on the
//! phone until the app restarts. Each book is saved as
//! `run-history-<account>.json` in the app's folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::run_book::AccountHistory;
use opnterm_core::run_history::{Again, LocalHistory, RunEntry, RunKind};
use opnterm_proto::ErrorCode;
use opnterm_state::now_ms;

use crate::core::Core;

/// The device name runs started here carry.
pub(crate) const DEVICE: &str = "Phone";

struct Book {
    history: Arc<Mutex<AccountHistory>>,
    /// The server has no run history (404).
    unsupported: bool,
}

/// The books of the phone's server accounts.
#[derive(Default)]
pub(crate) struct Books {
    books: HashMap<AccountId, Book>,
}

fn lock(h: &Mutex<AccountHistory>) -> MutexGuard<'_, AccountHistory> {
    h.lock().unwrap_or_else(|p| p.into_inner())
}

fn path(dir: &Path, a: AccountId) -> PathBuf {
    dir.join(format!("run-history-{}.json", a.0))
}

impl Books {
    fn book(&mut self, dir: &Path, a: AccountId) -> &mut Book {
        self.books.entry(a).or_insert_with(|| {
            let history = std::fs::read_to_string(path(dir, a))
                .map(|t| AccountHistory::from_json(&t, DEVICE))
                .unwrap_or_default();
            Book {
                history: Arc::new(Mutex::new(history)),
                unsupported: false,
            }
        })
    }
}

fn save(dir: &Path, a: AccountId, h: &Mutex<AccountHistory>) {
    let json = lock(h).to_json();
    let _ = std::fs::write(path(dir, a), json);
}

impl Core {
    fn books(&self) -> MutexGuard<'_, Books> {
        self.books.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn runs_dir(&self) -> PathBuf {
        self.runs_state().dir().to_path_buf()
    }

    /// A run started or changed here: into the book of its workspace's
    /// account, if it has one (sent with the next sync round).
    pub(crate) fn record_run(&self, entry: RunEntry) {
        let Some(a) = entry.workspace.and_then(|ws| self.data().account_of(ws)) else {
            return;
        };
        let dir = self.runs_dir();
        let h = self.books().book(&dir, a).history.clone();
        lock(&h).record(entry);
        save(&dir, a, &h);
    }

    /// A finished action (Docker, Services, tunnels on the server): kept on
    /// the phone and recorded for its account.
    pub(crate) fn log_run(&self, entry: RunEntry) {
        self.runs_state().remember(entry.clone());
        self.record_run(entry);
    }

    /// An action on host `host_id` (Docker, Services, tunnels on the
    /// server), running from now, for [`Core::log_run`] when it is done;
    /// `None` when the host is not in an open workspace.
    pub(crate) fn run_action(
        &self,
        kind: RunKind,
        title: &str,
        host_id: &str,
        again: Option<Again>,
    ) -> Option<RunEntry> {
        let id = uuid::Uuid::parse_str(host_id).ok()?;
        let data = self.data();
        let ws: WorkspaceId = Self::host_workspace(&data, id).ok()?;
        let name = data
            .snapshot(ws)?
            .hosts
            .iter()
            .find(|h| h.id.0 == id)?
            .name
            .clone();
        Some(RunEntry::action(
            kind,
            title,
            ws,
            HostId(id),
            &name,
            DEVICE,
            again,
            now_ms(),
        ))
    }

    /// Account `a`'s run history round, after its sync round: the phone's
    /// older runs the first time, what is queued, then the newest page.
    /// Call with the server work lock held (the session's refresh token).
    pub(crate) fn history_round(&self, a: AccountId) {
        let dir = self.runs_dir();
        let (h, unsupported) = {
            let mut b = self.books();
            let b = b.book(&dir, a);
            (b.history.clone(), b.unsupported)
        };
        if unsupported {
            return;
        }
        let Some((client, shared)) = self.live_session(a) else {
            return;
        };
        // Taken before the data: the runs lock is never taken under it.
        let local: Option<LocalHistory> =
            (!lock(&h).backfilled).then(|| self.runs_state().local_copy());
        let vault = {
            let data = self.data();
            let Some((_, v)) = data.account_store(a) else {
                return;
            };
            if let Some(local) = local {
                let workspaces = data.workspaces_of(a);
                lock(&h).backfill(&local, |r| {
                    r.workspace.is_some_and(|w| workspaces.contains(&w))
                });
            }
            v.duplicate()
        };
        let r = self
            .runtime
            .block_on(opnterm_sync::history::round(&client, &shared, &vault, &h));
        self.settle(a, &shared);
        if let Err(e) = r
            && e.code() == Some(ErrorCode::NotFound)
        {
            self.books().book(&dir, a).unsupported = true;
        }
        save(&dir, a, &h);
    }
}

#[uniffi::export]
impl Core {
    /// Snippet `snippet_id` was typed into terminals of hosts `host_ids`:
    /// kept in the run history (#108), one entry per workspace. Typed, so
    /// there is no exit code. Hosts not saved (quick connect) are left out.
    pub fn snippet_sent(&self, snippet_id: String, host_ids: Vec<String>) {
        let Ok(sid) = uuid::Uuid::parse_str(&snippet_id) else {
            return;
        };
        let now = now_ms();
        let mut entries: Vec<RunEntry> = Vec::new();
        {
            let data = self.data();
            for h in &host_ids {
                let Ok(id) = uuid::Uuid::parse_str(h) else {
                    continue;
                };
                let Ok(ws) = Self::host_workspace(&data, id) else {
                    continue;
                };
                let Some(snap) = data.snapshot(ws) else {
                    continue;
                };
                let (Some(host), Some(snippet)) = (
                    snap.hosts.iter().find(|x| x.id.0 == id),
                    snap.snippets.iter().find(|s| s.id.0 == sid),
                ) else {
                    continue;
                };
                let i = match entries.iter().position(|e| e.workspace == Some(ws)) {
                    Some(i) => i,
                    None => {
                        let mut e = RunEntry::new(RunKind::Snippet, &snippet.name, Vec::new(), now);
                        e.workspace = Some(ws);
                        e.device = DEVICE.into();
                        e.detail = "Typed into the terminal".into();
                        e.again = Some(Again::Snippet {
                            snippet: snippet.id,
                        });
                        entries.push(e);
                        entries.len() - 1
                    }
                };
                let mut t = opnterm_core::run_history::RunTarget::new(Some(host.id), &host.name);
                t.start(now);
                t.done(now);
                entries[i].targets.push(t);
            }
        }
        for mut e in entries {
            e.finish_if_over(now);
            self.log_run(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::HostInput;
    use crate::networks::NetworkChoice;
    use crate::snippets::SnippetInput;

    #[test]
    fn a_snippet_on_a_local_host_stays_on_the_phone() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        let host = core
            .save_host(HostInput {
                id: None,
                name: "router".into(),
                address: "10.0.0.1".into(),
                port: None,
                protocol: "ssh".into(),
                username: "admin".into(),
                password: None,
                network: NetworkChoice::Inherit,
                workspace_id: None,
                tmux: None,
                private_key: None,
                key_passphrase: None,
                jump_host_id: None,
                on_server: None,
                about: None,
                credential_id: None,
                sections: None,
            })
            .unwrap();
        let snippet = core
            .save_snippet(SnippetInput {
                id: None,
                name: "Uptime".into(),
                body: "uptime".into(),
                workspace_id: None,
                host_ids: None,
            })
            .unwrap();
        core.snippet_sent(snippet, vec![host, "quick:10.0.0.2".into()]);
        let runs = core.runs();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].title, "Uptime");
        assert_eq!(runs[0].outcome, "Done");
        // The Local workspace has no account: no book was made.
        let books = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("run-history-"))
            .count();
        assert_eq!(books, 0);
    }
}
