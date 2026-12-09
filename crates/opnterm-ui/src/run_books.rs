// SPDX-License-Identifier: GPL-3.0-or-later
//! The run history of server accounts on this computer (#108).
//!
//! Every run is kept on this computer ([`crate::runs`]); a run on a host of
//! a server workspace also goes in that account's book
//! (`opnterm_core::run_book::AccountHistory`), which is sent, end-to-end
//! encrypted, to the account's server and read back from it, so the
//! account's other devices see it. Runs on Local workspace hosts never
//! leave the computer.
//!
//! [`tick`] (every second, with sync) sends what is queued, reads the
//! newest page every minute, and the first time sends this computer's
//! older runs of the account. A server that predates run history answers
//! 404: its account's runs then stay here until the app restarts.
//! Each book is saved as `run-history-<account>.json` in the data folder.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{App, AsyncApp, Entity, Global};
use opnterm_core::ids::AccountId;
use opnterm_core::run_book::AccountHistory;
use opnterm_core::run_history::RunEntry;
use opnterm_proto::ErrorCode;
use opnterm_state::{AppData, ServerStatus, now_ms};

use crate::server_sessions::{ServerSessions, account_call};

/// How often the newest entries are read again.
const REFRESH_MS: i64 = 60_000;
/// How long after a failed round sending is tried again.
const RETRY_MS: i64 = 30_000;

/// One account's book and how its rounds stand.
struct Book {
    history: Arc<Mutex<AccountHistory>>,
    busy: bool,
    last_round: i64,
    failed_at: Option<i64>,
    /// Changed since it was last saved.
    dirty: bool,
    /// The server has no run history (404).
    unsupported: bool,
}

/// The books of this computer's server accounts.
#[derive(Default)]
pub struct RunBooks {
    books: HashMap<AccountId, Book>,
    data: Option<Entity<AppData>>,
    /// Runs recorded before the first tick (no data yet).
    waiting: Vec<RunEntry>,
    /// Goes up whenever a book changes, so the Runs tab knows to read
    /// them again.
    rev: u64,
    /// "Load more" is reading older pages.
    loading: bool,
}

impl Global for RunBooks {}

fn lock(h: &Mutex<AccountHistory>) -> MutexGuard<'_, AccountHistory> {
    h.lock().unwrap_or_else(|p| p.into_inner())
}

/// The name runs started here carry ("Steve's MacBook").
pub fn device_name() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

fn path(a: AccountId) -> Option<PathBuf> {
    opnterm_state::paths::data_dir().map(|d| d.join(format!("run-history-{}.json", a.0)))
}

fn books(cx: &mut App) -> &mut RunBooks {
    cx.default_global::<RunBooks>()
}

fn book_mut(a: AccountId, cx: &mut App) -> &mut Book {
    books(cx).books.entry(a).or_insert_with(|| {
        let history = path(a)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| AccountHistory::from_json(&t, &device_name()))
            .unwrap_or_default();
        let dirty = !history.outbox.is_empty();
        Book {
            history: Arc::new(Mutex::new(history)),
            busy: false,
            last_round: 0,
            failed_at: None,
            dirty,
            unsupported: false,
        }
    })
}

/// Account `a`'s book (loaded from its file the first time).
pub fn book(a: AccountId, cx: &mut App) -> Arc<Mutex<AccountHistory>> {
    book_mut(a, cx).history.clone()
}

/// The server of account `a` keeps run history (as far as is known: until
/// a round says otherwise, it is taken to).
pub fn server_keeps(a: AccountId, cx: &App) -> bool {
    cx.try_global::<RunBooks>()
        .and_then(|b| b.books.get(&a))
        .is_none_or(|b| !b.unsupported)
}

/// A run started or changed here: into the book of its workspace's
/// account, if it has one (sent at the next tick).
pub fn record(entry: RunEntry, cx: &mut App) {
    let Some(data) = books(cx).data.clone() else {
        books(cx).waiting.push(entry);
        return;
    };
    route(&data, entry, cx);
}

fn route(data: &Entity<AppData>, entry: RunEntry, cx: &mut App) {
    let Some(a) = entry.workspace.and_then(|ws| data.read(cx).account_of(ws)) else {
        return;
    };
    let b = book_mut(a, cx);
    lock(&b.history).record(entry);
    b.dirty = true;
    books(cx).rev += 1;
}

/// A finished action (Docker, Services, a tunnel): kept on this computer
/// and recorded for its account.
pub fn log(entry: RunEntry, cx: &mut App) {
    crate::runs::remember(entry.clone(), cx);
    record(entry, cx);
}

/// Called about every second (with sync): sends and reads what is due and
/// saves the books that changed.
pub fn tick(data: &Entity<AppData>, cx: &mut App) {
    if books(cx).data.is_none() {
        books(cx).data = Some(data.clone());
        let waiting = std::mem::take(&mut books(cx).waiting);
        for e in waiting {
            route(data, e, cx);
        }
    }
    let now = now_ms();
    let ready: Vec<AccountId> = {
        let d = data.read(cx);
        d.accounts()
            .iter()
            .map(|r| r.id)
            .filter(|a| {
                d.is_account_unlocked(*a)
                    && d.account_status(*a) == Some(ServerStatus::SignedIn)
                    && ServerSessions::live(*a, cx).is_some()
            })
            .collect()
    };
    for a in ready {
        backfill(data, a, cx);
        let b = book_mut(a, cx);
        if b.busy || b.unsupported {
            continue;
        }
        let queued = !lock(&b.history).outgoing().is_empty();
        let retry_ok = b.failed_at.is_none_or(|f| now - f >= RETRY_MS);
        let due = (queued && retry_ok) || now - b.last_round >= REFRESH_MS;
        if due {
            round(data, a, cx);
        }
    }
    save_dirty(cx);
}

/// Sends this computer's runs of account `a` from before #108 (once).
fn backfill(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let history = book(a, cx);
    if lock(&history).backfilled {
        return;
    }
    let local = opnterm_core::run_history::LocalHistory {
        runs: crate::runs::all(cx),
    };
    let mine: std::collections::HashSet<uuid::Uuid> = {
        let d = data.read(cx);
        local
            .runs
            .iter()
            .filter(|r| r.workspace.and_then(|ws| d.account_of(ws)) == Some(a))
            .map(|r| r.id)
            .collect()
    };
    lock(&history).backfill(&local, |r| mine.contains(&r.id));
    book_mut(a, cx).dirty = true;
}

fn round(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some(vault) = data.read(cx).account_vault(a).map(|v| v.duplicate()) else {
        return;
    };
    let history = book(a, cx);
    let rx = account_call(data, a, cx, move |client, shared| async move {
        opnterm_sync::history::round(&client, &shared, &vault, &history).await
    });
    let Some(rx) = rx else {
        return;
    };
    book_mut(a, cx).busy = true;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            let now = now_ms();
            books(cx).rev += 1;
            let b = book_mut(a, cx);
            b.busy = false;
            b.last_round = now;
            b.dirty = true;
            match r {
                Ok(Ok(_)) => b.failed_at = None,
                Ok(Err(e)) if e.code() == Some(ErrorCode::NotFound) => b.unsupported = true,
                _ => b.failed_at = Some(now),
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Changes each time a book changes.
pub fn rev(cx: &App) -> u64 {
    cx.try_global::<RunBooks>().map_or(0, |b| b.rev)
}

/// Every account's book (loaded from its file when not yet).
fn every_account(data: &Entity<AppData>, cx: &mut App) -> Vec<AccountId> {
    let ids: Vec<AccountId> = data.read(cx).accounts().iter().map(|r| r.id).collect();
    for a in &ids {
        book_mut(*a, cx);
    }
    ids
}

/// The runs in every account's book, newest first per book.
pub fn all_runs(data: &Entity<AppData>, cx: &mut App) -> Vec<RunEntry> {
    let mut out = Vec::new();
    for a in every_account(data, cx) {
        out.extend(lock(&book_mut(a, cx).history).runs.iter().cloned());
    }
    out
}

/// How many runs the books hold, and whether a server has older ones
/// ("Load more"; only for servers that keep run history).
pub fn loaded(data: &Entity<AppData>, cx: &mut App) -> (usize, bool) {
    let (mut n, mut more) = (0, false);
    for a in every_account(data, cx) {
        let b = book_mut(a, cx);
        let h = lock(&b.history);
        n += h.runs.len();
        more |= h.more_on_server && !b.unsupported;
    }
    (n, more)
}

/// "Load more" is reading.
pub fn loading_more(cx: &App) -> bool {
    cx.try_global::<RunBooks>().is_some_and(|b| b.loading)
}

/// Deletes run `id` from the book that has it (and, next, its server).
pub fn delete(id: uuid::Uuid, cx: &mut App) {
    let mut changed = false;
    for b in books(cx).books.values_mut() {
        let mut h = lock(&b.history);
        if h.get(id).is_some() {
            h.delete(id);
            drop(h);
            b.dirty = true;
            changed = true;
        }
    }
    if changed {
        books(cx).rev += 1;
        save_dirty(cx);
    }
}

/// "Clear run history" for every account (sent at the next tick).
pub fn clear_all(data: &Entity<AppData>, cx: &mut App) {
    for a in every_account(data, cx) {
        let b = book_mut(a, cx);
        lock(&b.history).clear_all();
        b.dirty = true;
    }
    books(cx).rev += 1;
    save_dirty(cx);
}

/// "Load more": the next older page of each signed-in account whose
/// server has more.
pub fn load_more(data: &Entity<AppData>, cx: &mut App) {
    if loading_more(cx) {
        return;
    }
    let mut pending = Vec::new();
    for a in every_account(data, cx) {
        let b = book_mut(a, cx);
        if b.unsupported || !lock(&b.history).more_on_server {
            continue;
        }
        let Some(vault) = data.read(cx).account_vault(a).map(|v| v.duplicate()) else {
            continue;
        };
        let history = book(a, cx);
        let rx = account_call(data, a, cx, move |client, shared| async move {
            opnterm_sync::history::load_older(&client, &shared, &vault, &history).await
        });
        if let Some(rx) = rx {
            pending.push((a, rx));
        }
    }
    if pending.is_empty() {
        return;
    }
    books(cx).loading = true;
    cx.refresh_windows();
    cx.spawn(async move |cx: &mut AsyncApp| {
        for (a, rx) in pending {
            let r = rx.recv().await;
            cx.update(|cx| {
                if let Ok(Err(e)) = &r
                    && e.code() == Some(ErrorCode::NotFound)
                {
                    book_mut(a, cx).unsupported = true;
                }
                book_mut(a, cx).dirty = true;
                books(cx).rev += 1;
            });
        }
        cx.update(|cx| {
            books(cx).loading = false;
            save_dirty(cx);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn save_dirty(cx: &mut App) {
    for (a, b) in books(cx).books.iter_mut().filter(|(_, b)| b.dirty) {
        b.dirty = false;
        let Some(p) = path(*a) else { continue };
        if let Some(dir) = p.parent() {
            let _ = opnterm_state::paths::ensure_private_dir(dir);
        }
        let _ = std::fs::write(p, lock(&b.history).to_json());
    }
}

/// A tunnel's entry (#108), running from now and kept at once, so the
/// account's other devices see it running: `title` ("Tunnel",
/// "Port forwards"), the host, its forwards.
pub fn tunnel_started(
    data: &Entity<AppData>,
    workspace: opnterm_core::ids::WorkspaceId,
    host: opnterm_core::ids::HostId,
    title: &str,
    forwards: &[opnterm_core::forward::PortForward],
    cx: &mut App,
) -> RunEntry {
    let name = data
        .read(cx)
        .snapshot(workspace)
        .and_then(|s| {
            s.hosts
                .iter()
                .find(|h| h.id == host)
                .map(|h| h.name.clone())
        })
        .unwrap_or_else(|| "Deleted host".into());
    let mut e = RunEntry::action(
        opnterm_core::run_history::RunKind::Tunnel,
        title,
        workspace,
        host,
        &name,
        &device_name(),
        Some(opnterm_core::run_history::Again::Tunnel),
        now_ms(),
    );
    e.detail = forwards
        .iter()
        .map(|f| f.describe())
        .collect::<Vec<_>>()
        .join(", ");
    log(e.clone(), cx);
    e
}

/// The tunnel of `entry` stopped: by itself or the user (`None`), or
/// because of `failed`.
pub fn tunnel_stopped(mut entry: RunEntry, failed: Option<&str>, cx: &mut App) {
    entry.action_ended(failed, now_ms());
    log(entry, cx);
}
