// SPDX-License-Identifier: GPL-3.0-or-later
//! The signed-in account's run history on this page (#108).
//!
//! Every run started here goes in this browser's own history
//! ([`crate::runs`]) and in the account's book, which is sent, end-to-end
//! encrypted, to the server and read back from it, so the account's other
//! devices see it. The book lives in this page only (the server has it);
//! it is sent after each run is recorded and read again every minute while
//! the vault is open. This browser's runs from before #108 go once (a mark
//! in its storage says they went). A server that predates run history
//! answers 404: then nothing more is tried until the page reloads.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::run_book::AccountHistory;
use opnterm_web_core::core::run_history::{LocalHistory, RunEntry};
use opnterm_web_core::proto::ErrorCode;
use opnterm_web_core::sync::history;
use uuid::Uuid;

use crate::app::{Ctx, Screen};

/// The device name runs started here carry.
pub(crate) const DEVICE: &str = "Web";

#[derive(Default)]
struct State {
    /// The account the book is of.
    user: Option<Uuid>,
    busy: bool,
    /// Something was recorded during a round: another follows.
    again: bool,
    unsupported: bool,
}

thread_local! {
    static BOOK: Arc<Mutex<AccountHistory>> = Arc::default();
    static STATE: RefCell<State> = RefCell::default();
    /// Bumped when the book changes (the run history screens follow it).
    static REV: ArcRwSignal<u64> = ArcRwSignal::new(0);
}

pub(crate) fn book() -> Arc<Mutex<AccountHistory>> {
    BOOK.with(Clone::clone)
}

fn lock(b: &Mutex<AccountHistory>) -> MutexGuard<'_, AccountHistory> {
    b.lock().unwrap_or_else(|p| p.into_inner())
}

/// Changes whenever the book does.
pub(crate) fn rev() -> ArcRwSignal<u64> {
    REV.with(Clone::clone)
}

fn bump() {
    rev().update(|r| *r += 1);
}

/// The signed-in account, vault open; a book of another account is
/// dropped.
fn current(ctx: Ctx) -> Option<Uuid> {
    let user = ctx
        .account
        .with_value(|a| a.as_ref().filter(|a| !a.is_locked()).map(|a| a.user().id))?;
    let other = STATE.with(|s| s.borrow().user.is_some_and(|u| u != user));
    if other {
        forget();
    }
    STATE.with(|s| s.borrow_mut().user = Some(user));
    Some(user)
}

/// A run started or changed here: into the account's book, and sent.
pub(crate) fn record(ctx: Ctx, entry: RunEntry) {
    if entry.workspace.is_none() || current(ctx).is_none() {
        return;
    }
    lock(&book()).record(entry);
    bump();
    kick(ctx);
}

/// A finished action (Docker, Services, a snippet, tunnels on the
/// server): kept in this browser and recorded for the account.
pub(crate) fn log(ctx: Ctx, entry: RunEntry) {
    crate::runs::remember(ctx, entry.clone());
    record(ctx, entry);
}

/// Sends what is queued and reads the newest entries (unless a round is
/// running: then another follows it).
pub(crate) fn kick(ctx: Ctx) {
    let go = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.unsupported {
            return false;
        }
        if s.busy {
            s.again = true;
            return false;
        }
        true
    });
    if !go || current(ctx).is_none() {
        return;
    }
    let Some((shared, vault)) = ctx.account.with_value(|a| {
        a.as_ref()
            .and_then(|a| a.vault_handle().map(|v| (a.shared(), v)))
    }) else {
        return;
    };
    STATE.with(|s| s.borrow_mut().busy = true);
    leptos::task::spawn_local(async move {
        let client = crate::app::client();
        let book = book();
        let r = history::round(&client, &shared, &vault, &book).await;
        let again = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            if matches!(&r, Err(e) if e.code() == Some(ErrorCode::NotFound)) {
                s.unsupported = true;
            }
            std::mem::take(&mut s.again)
        });
        bump();
        if again {
            kick(ctx);
        }
    });
}

fn sent_key(user: Uuid) -> String {
    format!("runs-sent:{user}")
}

/// Sends this browser's runs of `user` from before #108 (once).
pub(crate) fn backfill(ctx: Ctx, user: Uuid, local: &LocalHistory) {
    if current(ctx) != Some(user) {
        return;
    }
    let local = local.clone();
    leptos::task::spawn_local(async move {
        if browser::load(&sent_key(user)).await.is_some() || current(ctx) != Some(user) {
            return;
        }
        lock(&book()).backfill(&local, |r| r.workspace.is_some());
        browser::save(&sent_key(user), "1").await;
        kick(ctx);
    });
}

/// Signing out or another account: the book goes.
pub(crate) fn forget() {
    *lock(&book()) = AccountHistory::default();
    STATE.with(|s| *s.borrow_mut() = State::default());
    scheduled().set(Vec::new());
    bump();
}

/// Reads the newest entries every minute while the vault is open.
pub(crate) fn start(ctx: Ctx) {
    set_interval(
        move || {
            if ctx.screen.get_untracked() == Screen::Vault {
                kick(ctx);
            }
        },
        Duration::from_secs(60),
    );
}

/// An action on one host (Docker, Services, tunnels on the server),
/// running from now, for [`log`] when it is done.
pub(crate) fn action(
    ctx: Ctx,
    kind: opnterm_web_core::core::run_history::RunKind,
    title: &str,
    workspace: opnterm_web_core::core::ids::WorkspaceId,
    host: opnterm_web_core::core::ids::HostId,
    again: Option<opnterm_web_core::core::run_history::Again>,
) -> RunEntry {
    let name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_else(|| "Deleted host".into());
    RunEntry::action(
        kind,
        title,
        workspace,
        host,
        &name,
        DEVICE,
        again,
        browser::unix_ms(),
    )
}

/// Sets `host`'s tunnels on the server and keeps that in the run history
/// (#108): they run on the server, so the entry is the change.
pub(crate) async fn set_server_tunnels(
    ctx: Ctx,
    net: &opnterm_web_core::session::Net,
    host: Uuid,
    forwards: Vec<opnterm_web_core::proto::level2::TunnelForward>,
) -> Result<(), String> {
    use opnterm_web_core::core::run_history::{Again, RunKind};
    let ws = ctx.current_view().and_then(|v| {
        v.workspaces
            .iter()
            .find(|w| w.hosts.iter().any(|h| h.id.0 == host))
            .and_then(|w| w.workspace.as_ref().map(|w| w.id))
    });
    let texts: Vec<String> = forwards.iter().map(|f| f.text()).collect();
    let entry = ws.map(|ws| {
        let title = if texts.is_empty() {
            "Stop tunnels on the server"
        } else {
            "Tunnels on the server"
        };
        let mut e = action(
            ctx,
            RunKind::Tunnel,
            title,
            ws,
            opnterm_web_core::core::ids::HostId(host),
            Some(Again::ServerTunnels {
                forwards: texts.clone(),
            }),
        );
        e.detail = texts.join(", ");
        e
    });
    // Starting tunnels may wait for approval (#110); stopping them never.
    let mut approved = Vec::new();
    if let (Some(ws), false) = (ws, forwards.is_empty()) {
        let item = crate::approvals::Item::new(
            ws,
            opnterm_web_core::core::ids::HostId(host),
            opnterm_web_core::proto::approvals::ActionKind::Tunnel,
            "Tunnels on the server",
        )
        .detail(&texts.join(", "))
        .again(Again::ServerTunnels {
            forwards: texts.clone(),
        });
        match crate::approvals::gate(ctx, vec![item]).await {
            Ok(ids) => approved = ids,
            Err(why) => {
                if let Some(mut e) = entry {
                    e.action_ended(Some(&why), browser::unix_ms());
                    log(ctx, e);
                }
                return Err(why);
            }
        }
    }
    let r =
        opnterm_web_core::server::set_tunnels(net, host, forwards, approved.first().copied()).await;
    if r.is_ok() {
        crate::approvals::ran(ctx, approved);
    }
    if let Some(mut e) = entry {
        e.action_ended(r.as_ref().err().map(String::as_str), browser::unix_ms());
        log(ctx, e);
    }
    r
}

thread_local! {
    /// The account's scheduled runs, as the server last listed them.
    static SCHEDULED: ArcRwSignal<Vec<RunEntry>> = ArcRwSignal::new(Vec::new());
    /// "Load more" is reading an older page.
    static LOADING: ArcRwSignal<bool> = ArcRwSignal::new(false);
}

/// The account's runs this page has loaded, newest first.
pub(crate) fn runs() -> Vec<RunEntry> {
    lock(&book()).runs.clone()
}

/// The server has older runs than those loaded.
pub(crate) fn more() -> bool {
    lock(&book()).more_on_server && !STATE.with(|s| s.borrow().unsupported)
}

/// The scheduled runs (follows the last listing).
pub(crate) fn scheduled() -> ArcRwSignal<Vec<RunEntry>> {
    SCHEDULED.with(Clone::clone)
}

pub(crate) fn loading() -> ArcRwSignal<bool> {
    LOADING.with(Clone::clone)
}

/// Lists the account's scheduled runs again; none when the server can't
/// (an older server, or server sessions off).
pub(crate) fn fetch_scheduled(ctx: Ctx) {
    let Some(shared) = ctx
        .account
        .with_value(|a| a.as_ref().filter(|a| !a.is_locked()).map(|a| a.shared()))
    else {
        return;
    };
    leptos::task::spawn_local(async move {
        let r = history::scheduled_runs(&crate::app::client(), &shared).await;
        let list = r.map(|l| l.runs).unwrap_or_default();
        let v = ctx.current_view();
        let entries = list
            .iter()
            .map(|run| {
                let host = opnterm_web_core::core::ids::HostId(run.host);
                let name = v.as_ref().and_then(|v| {
                    v.workspaces
                        .iter()
                        .find_map(|w| w.host(host).map(|h| h.name.clone()))
                });
                history::scheduled_entry(run, name.as_deref())
            })
            .collect();
        scheduled().set(entries);
    });
}

/// "Load more": the next older page of the account's runs.
pub(crate) fn load_more(ctx: Ctx) {
    if loading().get_untracked() || current(ctx).is_none() {
        return;
    }
    let Some((shared, vault)) = ctx.account.with_value(|a| {
        a.as_ref()
            .and_then(|a| a.vault_handle().map(|v| (a.shared(), v)))
    }) else {
        return;
    };
    loading().set(true);
    leptos::task::spawn_local(async move {
        let book = book();
        let _ = history::load_older(&crate::app::client(), &shared, &vault, &book).await;
        loading().set(false);
        bump();
    });
}

/// Deletes one of the account's runs, here and on the server.
pub(crate) fn delete(ctx: Ctx, id: Uuid) {
    if lock(&book()).get(id).is_none() {
        return;
    }
    lock(&book()).delete(id);
    bump();
    kick(ctx);
}

/// "Clear run history": every run of the account, here and on the server.
pub(crate) fn clear(ctx: Ctx) {
    if current(ctx).is_none() {
        return;
    }
    lock(&book()).clear_all();
    bump();
    kick(ctx);
}
