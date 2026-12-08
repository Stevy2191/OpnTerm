// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs sync rounds for the signed-in accounts, when the [`SyncDriver`]
//! says so. A round is a task on this (the UI) thread: each step reads or
//! writes the store here (prepare, apply: one transaction per page), and
//! each request is sent on the app's runtime. The round holds the session's
//! busy guard, so locking waits for it like for any server call; a round
//! that finds its account locked between steps stops there.

use gpui::{App, Entity, Global};
use opnterm_core::ids::AccountId;
use opnterm_state::{AppData, RemovedWorkspace, ServerStatus, SyncDriver, SyncStatus, now_ms};
use opnterm_sync::{
    NetRequest, NetResponse, Round, RoundReport, SyncError, pull_items, push_items,
};

use crate::offload::spawn_async;
use crate::server_sessions::{ServerSessions, settle};

#[derive(Default)]
pub struct SyncRunner {
    driver: SyncDriver,
    /// Workspaces deleted on another device, for the window to close
    /// their tabs and say so.
    removed: Vec<RemovedWorkspace>,
}

impl Global for SyncRunner {}

impl SyncRunner {
    /// The account's sync state (for its dot and Settings).
    pub fn status(a: AccountId, cx: &App) -> Option<SyncStatus> {
        cx.try_global::<SyncRunner>()
            .and_then(|r| r.driver.status(a).cloned())
    }

    /// Items the last round could not upload.
    pub fn rejected(a: AccountId, cx: &App) -> Vec<(uuid::Uuid, opnterm_proto::ErrorCode)> {
        cx.try_global::<SyncRunner>()
            .map(|r| r.driver.rejected(a).to_vec())
            .unwrap_or_default()
    }

    pub fn is_running(a: AccountId, cx: &App) -> bool {
        cx.try_global::<SyncRunner>()
            .is_some_and(|r| r.driver.is_running(a))
    }

    /// Workspaces removed by sync since the last call.
    pub fn take_removed(cx: &mut App) -> Vec<RemovedWorkspace> {
        if cx
            .try_global::<SyncRunner>()
            .is_none_or(|r| r.removed.is_empty())
        {
            return Vec::new();
        }
        std::mem::take(&mut cx.default_global::<SyncRunner>().removed)
    }

    fn driver(cx: &mut App) -> &mut SyncDriver {
        &mut cx.default_global::<SyncRunner>().driver
    }
}

/// "Sync now" for an account.
pub fn sync_now(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    SyncRunner::driver(cx).request(a);
    sync_tick(data, cx);
}

/// Called about every second: tells the driver which accounts are signed
/// in and what changed, and starts the rounds that are due.
pub fn sync_tick(data: &Entity<AppData>, cx: &mut App) {
    let now = now_ms();
    let (ready, changed): (Vec<AccountId>, Vec<AccountId>) = {
        let ready = {
            let d = data.read(cx);
            d.accounts()
                .iter()
                .map(|r| r.id)
                .filter(|a| {
                    d.is_account_unlocked(*a)
                        && d.account_status(*a) == Some(ServerStatus::SignedIn)
                        && ServerSessions::live(*a, cx).is_some()
                })
                .collect::<Vec<_>>()
        };
        let changed = data.update(cx, |d, _| d.take_changed_accounts());
        (ready, changed)
    };
    let all: Vec<AccountId> = data.read(cx).accounts().iter().map(|r| r.id).collect();
    let driver = SyncRunner::driver(cx);
    let mut locked = Vec::new();
    for a in &all {
        if ready.contains(a) {
            if !driver.knows(*a) {
                driver.on_unlock(*a);
            }
        } else if driver.knows(*a) {
            driver.on_lock(*a);
            locked.push(*a);
        }
    }
    for a in locked {
        crate::look_sync::forget(a, cx);
    }
    let driver = SyncRunner::driver(cx);
    for a in changed {
        driver.on_local_change(a, now);
    }
    let due = driver.on_tick(now);
    crate::look_sync::tick(data, cx);
    for a in due {
        run_round(data, a, cx);
    }
}

fn finish(data: &Entity<AppData>, a: AccountId, r: Result<RoundReport, SyncError>, cx: &mut App) {
    let mut r = r;
    if let Ok(report) = &r {
        let changed = report.changed.clone();
        let done = data.update(cx, |d, cx| {
            let r = d.sync_round_done(a, &changed);
            cx.notify();
            r
        });
        match done {
            Ok(removed) => {
                cx.default_global::<SyncRunner>().removed.extend(removed);
                crate::look_sync::after_round(data, a, cx);
            }
            Err(e) => r = Err(SyncError::Protocol(format!("local data: {e}"))),
        }
    }
    SyncRunner::driver(cx).on_round_done(a, r.as_ref(), now_ms());
    data.update(cx, |_, cx| cx.notify());
}

/// One step on this thread: the next request, after the pull/push hook.
fn step_next(
    data: &Entity<AppData>,
    a: AccountId,
    round: &mut Round,
    hooked: &mut bool,
    cx: &mut App,
) -> Result<Option<NetRequest>, SyncError> {
    data.update(cx, |d, _| {
        if !*hooked && round.pull_done() {
            *hooked = true;
            let infos = round.report().workspace_infos.clone();
            d.sync_pull_done(a, &infos)
                .map_err(|e| SyncError::Protocol(format!("local data: {e}")))?;
        }
        let (mut store, vault) = d.account_store(a).ok_or(SyncError::SignedOut)?;
        round.next(&mut store, vault)
    })
}

fn step_handle(
    data: &Entity<AppData>,
    a: AccountId,
    round: &mut Round,
    resp: NetResponse,
    cx: &mut App,
) -> Result<(), SyncError> {
    data.update(cx, |d, _| {
        let (mut store, vault) = d.account_store(a).ok_or(SyncError::SignedOut)?;
        round.handle(&mut store, vault, resp)
    })
}

fn run_round(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some((client, shared, busy)) = ServerSessions::live_busy(a, cx) else {
        SyncRunner::driver(cx).on_round_done(a, Err(&SyncError::SignedOut), now_ms());
        return;
    };
    data.update(cx, |_, cx| cx.notify());
    let data = data.clone();
    cx.spawn(async move |cx| {
        let mut round = Round::new();
        let mut hooked = false;
        let result: Result<RoundReport, SyncError> = async {
            loop {
                let req = cx.update(|cx| step_next(&data, a, &mut round, &mut hooked, cx))?;
                let Some(req) = req else {
                    break;
                };
                let (c, s) = (client.clone(), shared.clone());
                let rx = cx.update(|cx| {
                    spawn_async(cx, async move {
                        match req {
                            NetRequest::Pull { since } => {
                                pull_items(&c, &s, since).await.map(NetResponse::Pull)
                            }
                            NetRequest::Push(r) => {
                                push_items(&c, &s, &r).await.map(NetResponse::Push)
                            }
                        }
                    })
                });
                let resp = rx
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
                // Store a rotated refresh token (or sign out) right away.
                cx.update(|cx| settle(&data, a, cx));
                let resp = resp?;
                cx.update(|cx| step_handle(&data, a, &mut round, resp, cx))?;
            }
            Ok(round.report().clone())
        }
        .await;
        cx.update(|cx| {
            finish(&data, a, result, cx);
            drop(busy);
        });
    })
    .detach();
}
