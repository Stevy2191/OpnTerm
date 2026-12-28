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

use opnterm_core::ids::{AccountId, HostId, ScriptId, SnippetId, WorkspaceId};
use opnterm_core::run_book::{
    AccountHistory, AgainLookup, AgainPlan, RunFilter, again_plan, choices, merged, searching_text,
};
use opnterm_core::run_history::{Again, LocalHistory, RunEntry, RunKind};
use opnterm_core::services::{Service, ServiceState};
use opnterm_proto::ErrorCode;
use opnterm_state::{AppData, now_ms};
use uuid::Uuid;

use crate::core::{Core, parse_id};
use crate::error::MobileError;
use crate::runs::{RunSummary, summary};
use crate::session::Session;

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
    /// Each account's scheduled runs, as its server last listed them (not
    /// kept: read again by [`Core::refresh_run_history`]).
    scheduled: HashMap<AccountId, Vec<RunEntry>>,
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

/// Which runs the Run history screen shows (#108).
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RunHistoryFilter {
    /// A host's name, from [`RunHistoryList::hosts`].
    pub host: Option<String>,
    /// A device, from [`RunHistoryList::devices`].
    pub device: Option<String>,
    /// A kind's label ("Docker"), from [`RunHistoryList::kinds`].
    pub kind: Option<String>,
    /// Failed or partly failed runs only.
    pub failed_only: bool,
    /// Words to find in the title, hosts, errors and output.
    pub search: String,
}

/// The Run history screen's list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunHistoryList {
    /// The runs that match, newest first.
    pub runs: Vec<RunSummary>,
    /// What the filters offer, over every loaded run.
    pub hosts: Vec<String>,
    pub devices: Vec<String>,
    pub kinds: Vec<String>,
    /// "Searching the last 120 runs. Load more to search older ones." (""
    /// without a filter).
    pub searching: String,
    /// A server has older runs ([`Core::load_more_runs`]).
    pub can_load_more: bool,
}

/// What Run again does with a run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RunAgain {
    /// The run has no Run again (an older entry, or a newer kind).
    NotOffered,
    /// Shown greyed out, with why ("web-1 no longer exists.").
    Unavailable { why: String },
    /// The run form, filled in with the script and these hosts.
    Script {
        script_id: String,
        host_ids: Vec<String>,
    },
    /// Send the snippet again to these hosts' terminals (ask for its
    /// values first, if it has any).
    Snippet {
        snippet_id: String,
        host_ids: Vec<String>,
    },
    /// Ask `question`; then, with `on_host`, connect to `host_id` and call
    /// [`Core::run_again_on_host`] (Docker, Services), else call
    /// [`Core::run_again_on_server`] (tunnels on the server).
    Confirm {
        question: String,
        host_id: String,
        on_host: bool,
    },
    /// Run now on the scheduled snippet ([`Core::run_scheduled_now`]).
    Schedule {
        account_id: String,
        schedule_id: String,
    },
}

/// Hosts, scripts and snippets in the phone's open workspaces.
struct Lookup<'a>(&'a AppData);

impl AgainLookup for Lookup<'_> {
    fn has_host(&self, ws: WorkspaceId, host: HostId) -> bool {
        self.0
            .snapshot(ws)
            .is_some_and(|s| s.hosts.iter().any(|h| h.id == host))
    }
    fn has_script(&self, ws: WorkspaceId, script: ScriptId) -> bool {
        self.0
            .snapshot(ws)
            .is_some_and(|s| s.scripts.iter().any(|x| x.id == script))
    }
    fn has_snippet(&self, ws: WorkspaceId, snippet: SnippetId) -> bool {
        self.0
            .snapshot(ws)
            .is_some_and(|s| s.snippets.iter().any(|x| x.id == snippet))
    }
}

const KINDS: [RunKind; 8] = [
    RunKind::Script,
    RunKind::Snippet,
    RunKind::Docker,
    RunKind::Service,
    RunKind::Tunnel,
    RunKind::Scheduled,
    RunKind::Approval,
    RunKind::Other,
];

/// A run found for the screen: where it is kept.
pub(crate) struct Found {
    pub(crate) entry: RunEntry,
    pub(crate) live: bool,
    /// The account whose server listed it (a scheduled run).
    pub(crate) scheduled_by: Option<AccountId>,
}

impl Core {
    /// The books of every account here, loaded from their files.
    fn all_books(&self) -> Vec<(AccountId, Arc<Mutex<AccountHistory>>)> {
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        let dir = self.runs_dir();
        let mut b = self.books();
        for a in accounts {
            b.book(&dir, a);
        }
        b.books
            .iter()
            .map(|(a, b)| (*a, b.history.clone()))
            .collect()
    }

    /// Every run the screen shows: the phone's own, then each account's,
    /// then the servers' scheduled runs, newest first, each once. Also the
    /// ids still running here and whether a server has older runs.
    fn every_run(&self) -> (Vec<RunEntry>, Vec<Uuid>, bool) {
        let (local, live) = self.runs_state().local_and_live();
        let books = self.all_books();
        let mut lists = vec![local];
        let mut more = false;
        for (_, h) in &books {
            let h = lock(h);
            more |= h.more_on_server;
            lists.push(h.runs.clone());
        }
        lists.extend(self.books().scheduled.values().cloned());
        // Approval requests (#110), as the server lists them.
        lists.push(crate::approvals::history_entries(self));
        let refs: Vec<&[RunEntry]> = lists.iter().map(Vec::as_slice).collect();
        let all = merged(&refs).into_iter().cloned().collect();
        (all, live, more)
    }

    /// Run `id`, wherever it is kept.
    pub(crate) fn find_run(&self, id: Uuid) -> Option<Found> {
        let (local, live) = self.runs_state().local_and_live();
        if let Some(entry) = local.into_iter().find(|r| r.id == id) {
            return Some(Found {
                live: live.contains(&id),
                entry,
                scheduled_by: None,
            });
        }
        for (_, h) in self.all_books() {
            if let Some(entry) = lock(&h).get(id).cloned() {
                return Some(Found {
                    entry,
                    live: false,
                    scheduled_by: None,
                });
            }
        }
        let scheduled = {
            let b = self.books();
            b.scheduled.iter().find_map(|(a, list)| {
                list.iter().find(|r| r.id == id).map(|r| Found {
                    entry: r.clone(),
                    live: false,
                    scheduled_by: Some(*a),
                })
            })
        };
        scheduled.or_else(|| {
            crate::approvals::history_entries(self)
                .into_iter()
                .find(|r| r.id == id)
                .map(|entry| Found {
                    entry,
                    live: false,
                    scheduled_by: None,
                })
        })
    }

    /// Deletes run `id` from every account's book that has it (sent with
    /// the next round).
    pub(crate) fn delete_from_books(&self, id: Uuid) {
        let dir = self.runs_dir();
        for (a, h) in self.all_books() {
            let had = lock(&h).get(id).is_some();
            if had {
                lock(&h).delete(id);
                save(&dir, a, &h);
            }
        }
    }

    /// Account `a`'s scheduled runs, read again from its server. Call with
    /// the server work lock held.
    fn read_scheduled(&self, a: AccountId) {
        let Some((client, shared)) = self.live_session(a) else {
            return;
        };
        let names = self.host_names_of(a);
        let r = self.runtime.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(20),
                opnterm_sync::history::scheduled_runs(&client, &shared),
            )
            .await
        });
        self.settle(a, &shared);
        let list = match r {
            Ok(Ok(list)) => list
                .runs
                .iter()
                .map(|run| {
                    let name = names
                        .iter()
                        .find(|(id, _)| *id == run.host)
                        .map(|(_, n)| n.as_str());
                    opnterm_sync::history::scheduled_entry(run, name)
                })
                .collect(),
            // An older server: none.
            Ok(Err(e)) if e.code() == Some(ErrorCode::NotFound) => Vec::new(),
            // Offline or slow: keep what was listed.
            _ => return,
        };
        self.books().scheduled.insert(a, list);
    }

    /// The names of the hosts in account `a`'s workspaces.
    fn host_names_of(&self, a: AccountId) -> Vec<(Uuid, String)> {
        let data = self.data();
        data.workspaces_of(a)
            .into_iter()
            .filter_map(|ws| data.snapshot(ws))
            .flat_map(|s| s.hosts.iter().map(|h| (h.id.0, h.name.clone())))
            .collect()
    }

    /// The signed-in accounts with a live session.
    fn live_accounts(&self) -> Vec<AccountId> {
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        accounts
            .into_iter()
            .filter(|a| self.live_session(*a).is_some())
            .collect()
    }

    /// The run's one host, for an action done again.
    fn action_host(run: &RunEntry) -> Result<String, MobileError> {
        run.targets
            .first()
            .and_then(|t| t.host)
            .map(|h| h.0.to_string())
            .ok_or(MobileError::NotFound)
    }
}

#[uniffi::export]
impl Core {
    /// The Run history screen's list (#108): the phone's runs, every
    /// account's (from all its devices) and the servers' scheduled runs,
    /// newest first, filtered. Reads only what is loaded: see
    /// [`Core::refresh_run_history`] and [`Core::load_more_runs`].
    pub fn run_history(&self, filter: RunHistoryFilter) -> RunHistoryList {
        let (all, live, more) = self.every_run();
        let f = RunFilter {
            host: filter.host.filter(|h| !h.is_empty()),
            device: filter.device.filter(|d| !d.is_empty()),
            kind: filter
                .kind
                .and_then(|k| KINDS.into_iter().find(|x| x.label() == k)),
            failed_only: filter.failed_only,
            search: filter.search,
        };
        let (hosts, devices, kinds) = choices(&all);
        RunHistoryList {
            runs: f
                .apply(&all)
                .into_iter()
                .map(|e| summary(e, live.contains(&e.id)))
                .collect(),
            hosts,
            devices,
            kinds: kinds.iter().map(|k| k.label().to_string()).collect(),
            searching: searching_text(&f, all.len(), more),
            can_load_more: more,
        }
    }

    /// Sends what is queued and reads each signed-in account's newest runs
    /// and scheduled runs. Blocks: call it off the main thread.
    pub fn refresh_run_history(&self) {
        let _work = self.server_work();
        for a in self.live_accounts() {
            self.history_round(a);
            self.read_scheduled(a);
        }
    }

    /// "Load more": the next older page of each account whose server has
    /// more. Blocks: call it off the main thread.
    pub fn load_more_runs(&self) -> Result<(), MobileError> {
        let _work = self.server_work();
        let dir = self.runs_dir();
        let mut failed = None;
        for a in self.live_accounts() {
            let (h, unsupported) = {
                let mut b = self.books();
                let b = b.book(&dir, a);
                (b.history.clone(), b.unsupported)
            };
            if unsupported || !lock(&h).more_on_server {
                continue;
            }
            let Some((client, shared)) = self.live_session(a) else {
                continue;
            };
            let Some(vault) = self.data().account_store(a).map(|(_, v)| v.duplicate()) else {
                continue;
            };
            let r = self.runtime.block_on(opnterm_sync::history::load_older(
                &client, &shared, &vault, &h,
            ));
            self.settle(a, &shared);
            if let Err(e) = r {
                failed = Some(e.user_message());
            }
            save(&dir, a, &h);
        }
        match failed {
            Some(why) => Err(MobileError::Invalid(why)),
            None => Ok(()),
        }
    }

    /// "Clear run history": every run on the phone and of every account
    /// (on its server and devices, at the next round), except those still
    /// running here. Scheduled runs stay: the server keeps them.
    pub fn clear_run_history(&self) {
        self.runs_state().clear_finished();
        let dir = self.runs_dir();
        for (a, h) in self.all_books() {
            lock(&h).clear_all();
            save(&dir, a, &h);
        }
    }

    /// What Run again does with run `id`.
    pub fn run_again(&self, id: String) -> RunAgain {
        let Some(found) = Uuid::parse_str(&id).ok().and_then(|id| self.find_run(id)) else {
            return RunAgain::NotOffered;
        };
        let plan = {
            let data = self.data();
            again_plan(&found.entry, &Lookup(&data))
        };
        let ids = |hosts: Vec<HostId>| hosts.iter().map(|h| h.0.to_string()).collect();
        match plan {
            None => RunAgain::NotOffered,
            Some(Err(why)) => RunAgain::Unavailable { why },
            Some(Ok(AgainPlan::Script { script, hosts, .. })) => RunAgain::Script {
                script_id: script.0.to_string(),
                host_ids: ids(hosts),
            },
            Some(Ok(AgainPlan::SaveConfigs { .. })) => RunAgain::Unavailable {
                why: "Configs are saved from the desktop app or the web page.".into(),
            },
            Some(Ok(AgainPlan::Snippet { snippet, hosts, .. })) => RunAgain::Snippet {
                snippet_id: snippet.0.to_string(),
                host_ids: ids(hosts),
            },
            Some(Ok(AgainPlan::Confirm {
                question,
                host,
                again,
                ..
            })) => match again {
                Again::Tunnel => RunAgain::Unavailable {
                    why: "Port forwards without a terminal start from a computer.".into(),
                },
                Again::ServerTunnels { .. } => RunAgain::Confirm {
                    question,
                    host_id: host.0.to_string(),
                    on_host: false,
                },
                _ => RunAgain::Confirm {
                    question,
                    host_id: host.0.to_string(),
                    on_host: true,
                },
            },
            Some(Ok(AgainPlan::Schedule { schedule })) => match found.scheduled_by {
                Some(a) => RunAgain::Schedule {
                    account_id: a.0.to_string(),
                    schedule_id: schedule.to_string(),
                },
                None => RunAgain::Unavailable {
                    why: "Its server is not signed in here.".into(),
                },
            },
        }
    }

    /// Does run `id`'s Docker or Services action again, over `session` (a
    /// command connection to its host); kept in the run history. Returns
    /// what to say ("Restarted nginx.").
    pub fn run_again_on_host(
        &self,
        session: Arc<Session>,
        id: String,
    ) -> Result<String, MobileError> {
        let found = self.find_run(parse_id(&id)?).ok_or(MobileError::NotFound)?;
        let host_id = Self::action_host(&found.entry)?;
        let host_name = found
            .entry
            .targets
            .first()
            .map(|t| t.name.clone())
            .unwrap_or_default();
        match found.entry.again {
            Some(Again::Container { name, action }) => {
                let (list, sudo) = self.containers_now(&session, &host_id)?;
                let c = list.into_iter().find(|c| c.name == name).ok_or_else(|| {
                    MobileError::Invalid(format!("{name} is no longer on {host_name}."))
                })?;
                self.container_act(&session, &host_id, sudo, c, action)
            }
            Some(Again::Project { name, action }) => {
                let (list, sudo) = self.containers_now(&session, &host_id)?;
                // Its folder and files, from a container of it; by name
                // alone when none is left (Up then needs them).
                let p = list
                    .into_iter()
                    .filter_map(|c| c.project)
                    .find(|p| p.name == name)
                    .unwrap_or(opnterm_core::docker::Project {
                        name,
                        ..Default::default()
                    });
                self.project_act(&session, &host_id, sudo, p, action)
            }
            Some(Again::Prune { kind }) => self.prune_act(&session, &host_id, false, kind),
            Some(Again::Service { unit, action }) => {
                let s = Service {
                    unit,
                    description: String::new(),
                    state: ServiceState::Other(String::new()),
                    boot: None,
                };
                self.service_act(&session, &host_id, &s, action)
            }
            _ => Err(MobileError::Invalid(
                "This run is not done again on its host.".into(),
            )),
        }
    }

    /// Sets run `id`'s host's tunnels on the server again; kept in the run
    /// history. Returns what to say. Blocks.
    pub fn run_again_on_server(&self, id: String) -> Result<String, MobileError> {
        let found = self.find_run(parse_id(&id)?).ok_or(MobileError::NotFound)?;
        let host_id = Self::action_host(&found.entry)?;
        match found.entry.again {
            Some(Again::ServerTunnels { forwards }) => {
                let stop = forwards.is_empty();
                self.set_server_tunnels(host_id, forwards)?;
                Ok(match stop {
                    true => "Stopped the tunnels on the server.".into(),
                    false => "Set the tunnels on the server.".into(),
                })
            }
            _ => Err(MobileError::Invalid(
                "This run is not done again on the server.".into(),
            )),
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
                about: None,
                credential_id: None,
                sections: None,
                winrm_http: None,
            })
            .unwrap();
        let snippet = core
            .save_snippet(SnippetInput {
                id: None,
                name: "Uptime".into(),
                body: "uptime".into(),
                workspace_id: None,
                host_ids: None,
                folder: None,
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
    fn entry(kind: RunKind, title: &str, host: &str, at: i64, failed: bool) -> RunEntry {
        let mut t = opnterm_core::run_history::RunTarget::new(None, host);
        t.start(at);
        match failed {
            true => t.fail("no", at + 10),
            false => t.done(at + 10),
        }
        let mut e = RunEntry::new(kind, title, vec![t], at);
        e.device = DEVICE.into();
        e.finish_if_over(at + 10);
        e
    }

    #[test]
    fn history_merges_filters_deletes_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        // The phone's own runs.
        core.log_run(entry(
            RunKind::Docker,
            "Restart nginx",
            "web-1",
            1_000,
            true,
        ));
        core.log_run(entry(RunKind::Snippet, "Uptime", "db-1", 2_000, false));
        // An account's run from another device, and a scheduled run.
        let a = AccountId(Uuid::new_v4());
        let mut other = entry(RunKind::Script, "update.sh", "web-2", 3_000, false);
        other.device = "Laptop".into();
        let other_id = other.id;
        {
            let rd = core.runs_dir();
            let h = core.books().book(&rd, a).history.clone();
            lock(&h).merge_newest(vec![other], true);
        }
        let mut sched = entry(RunKind::Scheduled, "Backup", "db-1", 4_000, false);
        let schedule = Uuid::new_v4();
        sched.again = Some(Again::Schedule { schedule });
        let sched_id = sched.id;
        core.books().scheduled.insert(a, vec![sched]);

        let all = core.run_history(RunHistoryFilter::default());
        let titles: Vec<&str> = all.runs.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Backup", "update.sh", "Uptime", "Restart nginx"]);
        assert_eq!(all.devices, ["Laptop", "Phone"]);
        assert!(all.can_load_more);
        assert_eq!(all.searching, "");
        assert!(!all.runs[0].deletable, "scheduled runs stay on the server");

        let failed = core.run_history(RunHistoryFilter {
            failed_only: true,
            ..Default::default()
        });
        assert_eq!(failed.runs.len(), 1);
        assert_eq!(failed.runs[0].title, "Restart nginx");
        let docker = core.run_history(RunHistoryFilter {
            kind: Some("Docker".into()),
            ..Default::default()
        });
        assert_eq!(docker.runs.len(), 1);
        let laptop = core.run_history(RunHistoryFilter {
            device: Some("Laptop".into()),
            search: "UPDATE".into(),
            ..Default::default()
        });
        assert_eq!(laptop.runs.len(), 1);
        assert_eq!(
            laptop.searching,
            "Searching the last 4 runs. Load more to search older ones."
        );

        // Another device's run opens, and a scheduled one is Run now.
        assert!(core.run_detail(other_id.to_string()).is_some());
        assert_eq!(
            core.run_again(sched_id.to_string()),
            RunAgain::Schedule {
                account_id: a.0.to_string(),
                schedule_id: schedule.to_string(),
            }
        );
        // An action without its host in a workspace: nothing to do again.
        assert_eq!(core.run_again(all.runs[3].id.clone()), RunAgain::NotOffered);

        // Delete goes to the account's book too, to be sent.
        core.delete_run(other_id.to_string());
        {
            let rd = core.runs_dir();
            let h = core.books().book(&rd, a).history.clone();
            assert!(lock(&h).get(other_id).is_none());
            assert_eq!(lock(&h).deletes, vec![other_id]);
        }
        assert_eq!(core.run_history(RunHistoryFilter::default()).runs.len(), 3);

        // Clear: the phone's and the account's; scheduled runs stay.
        core.clear_run_history();
        let left = core.run_history(RunHistoryFilter::default());
        assert_eq!(left.runs.len(), 1);
        assert_eq!(left.runs[0].kind, "Scheduled");
        let rd = core.runs_dir();
        let h = core.books().book(&rd, a).history.clone();
        assert!(lock(&h).clear);
    }
}
