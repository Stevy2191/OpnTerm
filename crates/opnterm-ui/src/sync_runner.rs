// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs sync rounds for the signed-in accounts, when the [`SyncDriver`]
//! says so. A round is a task on this (the UI) thread: each step reads or
//! writes the store here (prepare, apply: one transaction per page), and
//! each request is sent on the app's runtime. The round holds the session's
//! busy guard, so locking waits for it like for any server call; a round
//! that finds its account locked between steps stops there.

use std::sync::Arc;

use gpui::{App, AsyncApp, Entity, Global};
use opnterm_core::ids::AccountId;
use opnterm_core::ids::WorkspaceId;
use opnterm_proto::ErrorCode;
use opnterm_state::{
    AppData, HandOver, RemovedWorkspace, ServerStatus, SyncDriver, SyncStatus, now_ms,
};
use opnterm_sync::hub_move::{
    HubNet, Move, MoveNet, MoveReport, MoveRequest, MoveState, delete_workspace,
};
use opnterm_sync::shared::{self, SharedEnv, SharedHome, SharedRequest, SharedResponse};
use opnterm_sync::went_back::WentBack;
use opnterm_sync::{
    NetRequest, NetResponse, Round, RoundReport, SharedSession, SyncError, SyncStore,
    check_rollback, pull_items, push_items,
};

use crate::offload::spawn_async;
use crate::server_sessions::{Client, ServerSessions, settle};

#[derive(Default)]
pub struct SyncRunner {
    driver: SyncDriver,
    /// Workspaces deleted on another device, for the window to close
    /// their tabs and say so.
    removed: Vec<RemovedWorkspace>,
    /// Handing the accounts' workspaces to their server (#131).
    hand_over: HandOver,
    /// Servers that went back to before an update.
    went_back: WentBack,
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

    /// Why the account's workspaces are not handed over, for the
    /// workspace's header and Settings; and whether the person said "Not
    /// now" (Settings can ask again).
    pub fn hand_over_note(a: AccountId, cx: &App) -> Option<(String, bool)> {
        let h = &cx.try_global::<SyncRunner>()?.hand_over;
        Some((h.note(a)?.to_string(), h.declined(a)))
    }

    /// The next account to ask "Hand your server workspaces to this
    /// server?", with the fingerprint; [`answer_hand_over`] settles it.
    pub fn hand_over_question(cx: &App) -> Option<(AccountId, String)> {
        let h = &cx.try_global::<SyncRunner>()?.hand_over;
        h.questions().next().map(|(a, fp)| (a, fp.to_string()))
    }

    /// The next account to ask "Use the server's data here too?" about, and
    /// when its server went back; [`answer_went_back`] settles it.
    pub fn went_back_question(cx: &App) -> Option<(AccountId, Option<i64>)> {
        cx.try_global::<SyncRunner>()?.went_back.questions().next()
    }

    /// Whether the person said "Not now" to that (Settings can ask again).
    pub fn went_back_declined(a: AccountId, cx: &App) -> bool {
        cx.try_global::<SyncRunner>()
            .is_some_and(|r| r.went_back.declined(a))
    }

    fn driver(cx: &mut App) -> &mut SyncDriver {
        &mut cx.default_global::<SyncRunner>().driver
    }
}

/// The answer to the question of [`SyncRunner::hand_over_question`].
pub fn answer_hand_over(data: &Entity<AppData>, a: AccountId, yes: bool, cx: &mut App) {
    let r = cx.default_global::<SyncRunner>();
    if yes {
        r.hand_over.agree(a);
        sync_now(data, a, cx);
    } else {
        r.hand_over.decline(a);
    }
    data.update(cx, |_, cx| cx.notify());
}

/// The answer to the question of [`SyncRunner::went_back_question`].
pub fn answer_went_back(data: &Entity<AppData>, a: AccountId, yes: bool, cx: &mut App) {
    cx.default_global::<SyncRunner>().went_back.answer(a, yes);
    if yes {
        sync_now(data, a, cx);
    }
    data.update(cx, |_, cx| cx.notify());
}

/// Asks that again after "Not now".
pub fn ask_went_back_again(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    cx.default_global::<SyncRunner>().went_back.ask_again(a);
    data.update(cx, |_, cx| cx.notify());
}

/// Asks again after "Not now".
pub fn ask_hand_over_again(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    cx.default_global::<SyncRunner>().hand_over.ask_again(a);
    sync_now(data, a, cx);
}

/// "Sync now" for an account.
pub fn sync_now(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    SyncRunner::driver(cx).request(a);
    sync_tick(data, cx);
}

/// Sends `ws`'s changes to its server now, if it has any the server lacks;
/// the future says whether they got there. For a start on the server, which
/// connects with what it has.
pub fn send_changes(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    cx: &mut App,
) -> Option<opnterm_state::server_route::Unsent> {
    let a = data.read(cx).account_of(ws)?;
    if !data.read(cx).has_unsent(ws) {
        return None;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let data = data.clone();
    // A round that runs already may have looked for changes before these.
    let mut rounds = 1 + u8::from(SyncRunner::is_running(a, cx));
    cx.spawn(async move |cx| {
        let sent = loop {
            let running = cx.update(|cx| SyncRunner::is_running(a, cx));
            if !running {
                let unsent = cx.update(|cx| data.read(cx).has_unsent(ws));
                if !unsent || rounds == 0 {
                    break !unsent;
                }
                rounds -= 1;
                cx.update(|cx| sync_now(&data, a, cx));
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(50))
                .await;
        };
        let _ = tx.send(sent);
    })
    .detach();
    Some(Box::pin(async move { rx.await.unwrap_or(false) }))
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
    let runner = cx.default_global::<SyncRunner>();
    let driver = &mut runner.driver;
    let mut locked = Vec::new();
    for a in &all {
        if ready.contains(a) {
            if !driver.knows(*a) {
                driver.on_unlock(*a);
                runner.hand_over.on_unlock(*a);
            }
        } else if driver.knows(*a) {
            driver.on_lock(*a);
            runner.hand_over.on_lock(*a);
            runner.went_back.clear(*a);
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

fn local(e: opnterm_state::DataError) -> SyncError {
    SyncError::Protocol(format!("local data: {e}"))
}

/// `kept`: deleted workspaces the server still has to remove.
fn finish(
    data: &Entity<AppData>,
    a: AccountId,
    r: Result<RoundReport, SyncError>,
    kept: &[WorkspaceId],
    cx: &mut App,
) {
    let mut r = r;
    // Also after a round that failed: the server named them.
    let gone = data.update(cx, |d, _| d.take_removed());
    cx.default_global::<SyncRunner>().removed.extend(gone);
    if let Ok(report) = &r {
        let changed = report.changed.clone();
        let done = data.update(cx, |d, cx| {
            let r = d.sync_round_done(a, &changed, kept);
            cx.notify();
            r
        });
        match done {
            Ok(removed) => {
                cx.default_global::<SyncRunner>().removed.extend(removed);
                crate::look_sync::after_round(data, a, cx);
            }
            Err(e) => r = Err(local(e)),
        }
    }
    let went_back = &mut cx.default_global::<SyncRunner>().went_back;
    match &r {
        Ok(_) => went_back.clear(a),
        Err(SyncError::ServerWentBack { at }) => went_back.noticed(a, *at),
        Err(_) => {}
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
    let vanished = (!*hooked && round.pull_done()).then(|| round.report().vanished.clone());
    if let Some(vanished) = vanished.filter(|v| !v.is_empty()) {
        let gone = data.update(cx, |d, _| d.drop_vanished(a, &vanished).map_err(local))?;
        cx.default_global::<SyncRunner>().removed.extend(gone);
    }
    data.update(cx, |d, _| {
        if !*hooked && round.pull_done() {
            *hooked = true;
            let infos = round.report().workspace_infos.clone();
            d.sync_pull_done(a, &infos).map_err(local)?;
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

/// Runs a call of the round on the app's runtime, then stores a rotated
/// refresh token (or signs out) right away.
async fn call<R: Send + 'static>(
    data: &Entity<AppData>,
    a: AccountId,
    cx: &mut AsyncApp,
    f: impl Future<Output = Result<R, SyncError>> + Send + 'static,
) -> Result<R, SyncError> {
    let rx = cx.update(|cx| spawn_async(cx, f));
    let r = rx
        .recv()
        .await
        .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
    cx.update(|cx| settle(data, a, cx));
    r
}

/// Whether a workspace of the account has no key yet.
fn has_unregistered(data: &Entity<AppData>, a: AccountId, cx: &App) -> bool {
    data.read(cx).unregistered(a).is_ok_and(|w| !w.is_empty())
}

/// The shared workspaces' part of a round (#131).
struct Env<'a, 'c> {
    data: &'a Entity<AppData>,
    a: AccountId,
    client: &'a Arc<Client>,
    shared: &'a SharedSession,
    cx: &'c mut AsyncApp,
}

impl SharedEnv for Env<'_, '_> {
    fn with<R>(&mut self, f: impl FnOnce(&mut dyn SharedHome) -> R) -> R {
        let a = self.a;
        self.cx.update(|cx| {
            self.data.update(cx, |d, cx| {
                let r = f(&mut d.shared_home(a));
                cx.notify();
                r
            })
        })
    }

    async fn send(&mut self, r: SharedRequest) -> Result<SharedResponse, SyncError> {
        let (c, s) = (self.client.clone(), self.shared.clone());
        let sent = async move { shared::send(&c, &s, r).await };
        call(self.data, self.a, self.cx, sent).await
    }
}

/// Hands the account's workspaces to the server (#131). `None`: the person
/// has to be asked first.
async fn run_move(
    data: &Entity<AppData>,
    a: AccountId,
    client: &Arc<Client>,
    shared: &SharedSession,
    cx: &mut AsyncApp,
) -> Result<Option<MoveReport>, SyncError> {
    let input = cx.update(|cx| data.read(cx).move_input(a).map_err(local))?;
    let mut m = Move::new(input);
    loop {
        let state = cx.update(|cx| {
            let d = data.read(cx);
            let (_, vault) = d.account_store(a).ok_or(SyncError::SignedOut)?;
            m.next(vault)
        })?;
        match state {
            MoveState::Send(req) => {
                // Looking whether anything is to do is not a switch-over.
                if req != MoveRequest::List {
                    cx.update(|cx| {
                        SyncRunner::driver(cx).on_moving(a, true);
                        data.update(cx, |_, cx| cx.notify());
                    });
                }
                let (c, s) = (client.clone(), shared.clone());
                let resp = call(data, a, cx, async move {
                    let net = HubNet {
                        client: &*c,
                        shared: &s,
                    };
                    net.send(req).await
                })
                .await?;
                cx.update(|cx| {
                    let d = data.read(cx);
                    let (_, vault) = d.account_store(a).ok_or(SyncError::SignedOut)?;
                    m.handle(vault, resp)
                })?;
            }
            MoveState::NeedsConfirm { fingerprint } => {
                let answer = cx.update(|cx| {
                    cx.default_global::<SyncRunner>()
                        .hand_over
                        .answer(a, &fingerprint)
                });
                match answer {
                    Some(yes) => m.confirm(yes),
                    None => return Ok(None),
                }
            }
            MoveState::Finished(r) => return Ok(Some(r)),
        }
    }
}

/// The move before a round, when one is due.
async fn move_first(
    data: &Entity<AppData>,
    a: AccountId,
    client: &Arc<Client>,
    shared: &SharedSession,
    cx: &mut AsyncApp,
) -> Result<(), SyncError> {
    let due = cx.update(|cx| {
        let unregistered = has_unregistered(data, a, cx);
        cx.default_global::<SyncRunner>()
            .hand_over
            .due(a, unregistered)
    });
    if !due {
        return Ok(());
    }
    // A server that went back gets nothing before the person chose.
    let since = cx.update(|cx| {
        let d = data.read(cx);
        let (store, _) = d.account_store(a).ok_or(SyncError::SignedOut)?;
        store.server_revision().map_err(|e| local(e.into()))
    })?;
    if since > 0 {
        let (c, s) = (client.clone(), shared.clone());
        let page = call(data, a, cx, async move { pull_items(&c, &s, since).await }).await?;
        cx.update(|cx| {
            let d = data.read(cx);
            let (mut store, _) = d.account_store(a).ok_or(SyncError::SignedOut)?;
            check_rollback(&mut store, &page)
        })?;
    }
    let r = run_move(data, a, client, shared, cx).await;
    cx.update(|cx| {
        let r = match r {
            Ok(None) => Ok(()),
            Ok(Some(report)) => {
                cx.default_global::<SyncRunner>()
                    .hand_over
                    .finished(a, &report);
                data.update(cx, |d, _| d.finish_move(a, report).map_err(local))
            }
            Err(e) if cx.default_global::<SyncRunner>().hand_over.failed(a, &e) => Ok(()),
            Err(e) => Err(e),
        };
        SyncRunner::driver(cx).on_moving(a, false);
        data.update(cx, |_, cx| cx.notify());
        r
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
        let follow = cx.update(|cx| cx.default_global::<SyncRunner>().went_back.take_agreed(a));
        let mut round = if follow {
            Round::following()
        } else {
            Round::new()
        };
        let mut hooked = false;
        let mut kept = Vec::new();
        let before = cx.update(|cx| has_unregistered(&data, a, cx));
        let result: Result<RoundReport, SyncError> = async {
            if follow {
                // Without the copy nothing is taken over.
                cx.update(|cx| data.read(cx).copy_before_following().map_err(local))?;
            }
            let listed = {
                let mut env = Env {
                    data: &data,
                    a,
                    client: &client,
                    shared: &shared,
                    cx,
                };
                shared::listed(&mut env, follow).await?
            };
            if !follow {
                move_first(&data, a, &client, &shared, cx).await?;
            }
            loop {
                let req = cx.update(|cx| step_next(&data, a, &mut round, &mut hooked, cx))?;
                let Some(req) = req else {
                    break;
                };
                let (c, s) = (client.clone(), shared.clone());
                let resp = call(&data, a, cx, async move {
                    match req {
                        NetRequest::Pull { since } => {
                            pull_items(&c, &s, since).await.map(NetResponse::Pull)
                        }
                        NetRequest::Push(r) => push_items(&c, &s, &r).await.map(NetResponse::Push),
                    }
                })
                .await?;
                cx.update(|cx| step_handle(&data, a, &mut round, resp, cx))?;
            }
            // The server removes what is left of deleted workspaces.
            let gone = cx.update(|cx| data.read(cx).deleted_workspaces(a).map_err(local))?;
            for ws in gone {
                let (c, s) = (client.clone(), shared.clone());
                let r = call(
                    &data,
                    a,
                    cx,
                    async move { delete_workspace(&c, &s, ws.0).await },
                )
                .await;
                match r {
                    Ok(()) => {}
                    // It never knew it, or forgot it already.
                    Err(SyncError::Api(e)) if e.code == ErrorCode::NotFound => {}
                    Err(_) => kept.push(ws),
                }
            }
            let mut report = round.report().clone();
            let mut env = Env {
                data: &data,
                a,
                client: &client,
                shared: &shared,
                cx,
            };
            let rows = listed.unwrap_or_default();
            shared::rounds(&mut env, &rows, follow, &mut report).await?;
            Ok(report)
        }
        .await;
        cx.update(|cx| {
            let ok = result.is_ok();
            finish(&data, a, result, &kept, cx);
            // The account's first workspace just got its name: hand it over
            // now, not at the next check.
            if ok && !before && has_unregistered(&data, a, cx) {
                SyncRunner::driver(cx).request(a);
            }
            drop(busy);
        });
    })
    .detach();
}
