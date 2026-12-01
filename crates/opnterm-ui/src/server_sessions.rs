// SPDX-License-Identifier: GPL-3.0-or-later
//! The live sessions of unlocked server workspaces (access tokens stay in
//! memory only), and resuming them from the stored refresh token after an
//! unlock.

use std::collections::HashMap;
use std::sync::Arc;

use std::collections::HashSet;

use gpui::{App, Entity, EntityId, Global};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_state::{
    AppData, ResumeStart, ResumeTracker, ResumeVerdict, ServerStatus, SessionLockState,
    SettleAction, lock_must_wait, resume_start, settle_action,
};
use opnterm_sync::{
    Busy, HttpTransport, ServerAddress, ServerClient, Session, SharedSession, SyncError, logout,
    resume_session,
};

use crate::offload::spawn_async;

pub type Client = ServerClient<HttpTransport>;

/// A signed-in server workspace.
pub struct LiveSession {
    pub client: Arc<Client>,
    pub session: SharedSession,
    /// The session's rotation whose refresh token is stored.
    saved_rotation: u64,
}

impl LiveSession {
    fn lock_state(&self) -> SessionLockState {
        SessionLockState {
            busy: self.session.is_busy(),
            rotation: self.session.rotation(),
            saved_rotation: self.saved_rotation,
        }
    }

    /// A session whose refresh token is already stored.
    pub fn new(client: Arc<Client>, session: Session) -> Self {
        LiveSession {
            client,
            session: SharedSession::new(session),
            saved_rotation: 0,
        }
    }
}

/// Sessions by workspace. Locking clears them (but not the record of
/// resumes still running, which must outlive a lock).
#[derive(Default)]
pub struct ServerSessions {
    live: HashMap<WorkspaceId, LiveSession>,
    resumes: ResumeTracker,
}

impl Global for ServerSessions {}

impl ServerSessions {
    pub fn get(cx: &App) -> Option<&ServerSessions> {
        cx.try_global::<ServerSessions>()
    }

    pub fn session(&self, ws: WorkspaceId) -> Option<&LiveSession> {
        self.live.get(&ws)
    }

    pub fn insert(ws: WorkspaceId, live: LiveSession, cx: &mut App) {
        cx.default_global::<ServerSessions>().live.insert(ws, live);
    }

    /// The client and session of a signed-in workspace.
    pub fn live(ws: WorkspaceId, cx: &App) -> Option<(Arc<Client>, SharedSession)> {
        let l = Self::get(cx)?.live.get(&ws)?;
        Some((l.client.clone(), l.session.clone()))
    }

    /// [`Self::live`], with the session marked busy until the returned guard
    /// is dropped (move it into the call): locking waits for it.
    pub fn live_busy(ws: WorkspaceId, cx: &App) -> Option<(Arc<Client>, SharedSession, Busy)> {
        let (client, session) = Self::live(ws, cx)?;
        let busy = session.begin();
        Some((client, session, busy))
    }

    /// Whether locking must wait: a call with a session is running, a
    /// rotated refresh token is not stored yet, or a resume is in flight.
    /// Locking then would make the next unlock send a used refresh token,
    /// which revokes the session.
    pub fn lock_must_wait(cx: &App) -> bool {
        let Some(s) = Self::get(cx) else {
            return false;
        };
        let states: Vec<SessionLockState> = s.live.values().map(LiveSession::lock_state).collect();
        lock_must_wait(&states, s.resumes.any_running())
    }

    /// Forgets the session of `ws` (signed out).
    pub fn remove(ws: WorkspaceId, cx: &mut App) {
        if Self::get(cx).is_some_and(|s| s.live.contains_key(&ws)) {
            cx.default_global::<ServerSessions>().live.remove(&ws);
        }
    }

    /// Drops every access and refresh token held in memory.
    pub fn clear(cx: &mut App) {
        if let Some(s) = cx.try_global::<ServerSessions>()
            && !s.live.is_empty()
        {
            cx.default_global::<ServerSessions>().live.clear();
        }
    }
}

/// After a call with the session of `ws`: stores a rotated refresh token,
/// or, when the server ended the session, forgets it and shows the
/// workspace as signed out.
pub fn settle(data: &Entity<AppData>, ws: WorkspaceId, cx: &mut App) {
    let Some(l) = ServerSessions::get(cx).and_then(|s| s.live.get(&ws)) else {
        return;
    };
    let state = l.lock_state();
    let signed_out = l.session.is_signed_out();
    let mut stored = None;
    if settle_action(signed_out, state, None) == SettleAction::Store {
        let token = l.session.refresh_token();
        let record = data.read(cx).server_session(ws).ok().flatten();
        let ok = record.is_some_and(|mut record| {
            record.refresh_token = token;
            data.update(cx, |d, _| d.save_server_session(ws, &record))
                .is_ok()
        });
        stored = Some(ok);
    }
    match settle_action(signed_out, state, stored) {
        SettleAction::SignOut => sign_out_here(data, ws, cx),
        SettleAction::Store | SettleAction::Keep => {
            if stored == Some(true)
                && let Some(l) = cx.default_global::<ServerSessions>().live.get_mut(&ws)
            {
                l.saved_rotation = l.saved_rotation.max(state.rotation);
            }
        }
    }
}

/// Ends the session of `ws` on this computer: the server is told in the
/// background (best effort, after any refresh in flight), the session and
/// its stored record are dropped, and the workspace shows signed out.
fn sign_out_here(data: &Entity<AppData>, ws: WorkspaceId, cx: &mut App) {
    if let Some((client, shared)) = ServerSessions::live(ws, cx)
        && !shared.is_signed_out()
    {
        drop(spawn_async(cx, async move {
            opnterm_sync::sign_out(&client, &shared).await
        }));
    }
    ServerSessions::remove(ws, cx);
    let _ = data.update(cx, |d, _| d.clear_server_session(ws));
    set_status(data, ws, ServerStatus::SignedOut, cx);
}

/// Before a forced lock (sleep, screen lock, or a lock that waited too
/// long): every workspace whose session still has work in flight, an
/// unstored refresh token or a resume running is signed out here, so its
/// next unlock does not resume with a token that may already be used.
/// "Sign in again" recovers it.
pub fn prepare_forced_lock(data: &Entity<AppData>, cx: &mut App) {
    let Some(s) = ServerSessions::get(cx) else {
        return;
    };
    let mut todo: Vec<WorkspaceId> = s
        .live
        .iter()
        .filter(|(_, l)| l.lock_state().unsettled())
        .map(|(ws, _)| *ws)
        .collect();
    todo.extend(s.resumes.running());
    for ws in todo {
        sign_out_here(data, ws, cx);
    }
}

/// Runs a call with the session of `ws` on the app's runtime. The session
/// counts as busy (locking waits) from now until the result is back on this
/// thread and a rotated refresh token is stored ([`settle`]), whether or not
/// the view that asked still exists; then the result is passed on. `None`:
/// not signed in.
pub fn session_call<R, Fut>(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    cx: &mut App,
    call: impl FnOnce(Arc<Client>, SharedSession) -> Fut,
) -> Option<async_channel::Receiver<R>>
where
    R: Send + 'static,
    Fut: std::future::Future<Output = R> + Send + 'static,
{
    let (client, shared, busy) = ServerSessions::live_busy(ws, cx)?;
    let fut = call(client, shared);
    let rx = spawn_async(cx, async move { (fut.await, busy) });
    let (tx, out) = async_channel::bounded(1);
    let data = data.clone();
    cx.spawn(async move |cx| {
        let Ok((r, busy)) = rx.recv().await else {
            return;
        };
        cx.update(|cx| {
            settle(&data, ws, cx);
            drop(busy);
        });
        let _ = tx.send(r).await;
    })
    .detach();
    Some(out)
}

/// Dialogs that show a secret only once (recovery key, recovery codes):
/// locking waits while any of them does.
#[derive(Default)]
pub struct HeldSecrets(HashSet<EntityId>);

impl Global for HeldSecrets {}

impl HeldSecrets {
    /// Records whether the dialog `id` shows a one-time secret now.
    pub fn set(id: EntityId, shown: bool, cx: &mut App) {
        let has = cx
            .try_global::<HeldSecrets>()
            .is_some_and(|h| h.0.contains(&id));
        if has != shown {
            let h = cx.default_global::<HeldSecrets>();
            if shown {
                h.0.insert(id);
            } else {
                h.0.remove(&id);
            }
        }
    }

    /// Whether a one-time secret is on screen.
    pub fn any(cx: &App) -> bool {
        cx.try_global::<HeldSecrets>()
            .is_some_and(|h| !h.0.is_empty())
    }
}

/// A client for a stored server workspace. Plain HTTP to a local-network
/// host was confirmed when the workspace was added; to the internet it is
/// still refused.
pub fn client_for(url: &str) -> Result<Arc<Client>, SyncError> {
    let addr = ServerAddress::parse(url)?;
    Ok(Arc::new(ServerClient::new(HttpTransport::new(
        &addr, true,
    )?)))
}

/// For every unlocked server workspace without a sign-in state yet (just
/// unlocked), starts its session again from the stored refresh token, in
/// the background. Offline is not an error: the workspace works without
/// the server, and shows "offline".
///
/// At most one resume runs per workspace: a refresh token is single-use,
/// and a second resume with the same token (lock and unlock quickly) would
/// make the server revoke the session. A result is applied whenever the
/// workspace is unlocked when it arrives (an unlock that found the resume
/// running shows "connecting" meanwhile); one that ends while locked is
/// signed out again.
pub fn resume_sessions(data: &Entity<AppData>, cx: &mut App) {
    let mut connecting = Vec::new();
    let todo: Vec<(WorkspaceId, String, u64)> = {
        let d = data.read(cx);
        let running = |ws| ServerSessions::get(cx).is_some_and(|s| s.resumes.is_running(ws));
        d.workspaces()
            .iter()
            .filter_map(|w| match &w.kind {
                WorkspaceKind::Server { url } => {
                    match resume_start(d.server_status(w.id), running(w.id), d.is_unlocked(w.id)) {
                        ResumeStart::Start => Some((w.id, url.clone(), d.unlock_generation(w.id)?)),
                        ResumeStart::ShowConnecting => {
                            connecting.push(w.id);
                            None
                        }
                        ResumeStart::Nothing => None,
                    }
                }
                WorkspaceKind::Local => None,
            })
            .collect()
    };
    // Unlocked while a resume from an earlier unlock still runs: it will
    // be applied to this unlock when it ends.
    for ws in connecting {
        set_status(data, ws, ServerStatus::Connecting, cx);
    }
    for (ws, url, generation) in todo {
        start_resume(data, ws, &url, generation, cx);
    }
}

/// Tries to reach the server again for an offline workspace.
pub fn retry(data: &Entity<AppData>, ws: WorkspaceId, cx: &mut App) {
    let (url, generation) = {
        let d = data.read(cx);
        let Some(WorkspaceKind::Server { url }) = d.workspace(ws).map(|w| w.kind.clone()) else {
            return;
        };
        let Some(g) = d.unlock_generation(ws) else {
            return;
        };
        (url, g)
    };
    if ServerSessions::live(ws, cx).is_some() {
        return;
    }
    start_resume(data, ws, &url, generation, cx);
}

fn start_resume(data: &Entity<AppData>, ws: WorkspaceId, url: &str, generation: u64, cx: &mut App) {
    let record = data.read(cx).server_session(ws).ok().flatten();
    let Some(record) = record else {
        set_status(data, ws, ServerStatus::SignedOut, cx);
        return;
    };
    let Ok(client) = client_for(url) else {
        set_status(data, ws, ServerStatus::Offline, cx);
        return;
    };
    if !cx
        .default_global::<ServerSessions>()
        .resumes
        .start(ws, generation)
    {
        return;
    }
    set_status(data, ws, ServerStatus::Connecting, cx);
    let token = record.refresh_token.clone();
    let c2 = client.clone();
    let rx = spawn_async(cx, async move { resume_session(&c2, &token).await });
    let data = data.clone();
    cx.spawn(async move |cx| {
        let r = rx
            .recv()
            .await
            .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
        cx.update(|cx| {
            let current = data.read(cx).unlock_generation(ws);
            let verdict = cx
                .default_global::<ServerSessions>()
                .resumes
                .finish(ws, current);
            match verdict {
                ResumeVerdict::Apply | ResumeVerdict::ApplyLate => {
                    apply(&data, ws, record, client, r, cx)
                }
                ResumeVerdict::Stale => stale(client, r, cx),
            }
        });
    })
    .detach();
}

fn set_status(data: &Entity<AppData>, ws: WorkspaceId, status: ServerStatus, cx: &mut App) {
    data.update(cx, |d, cx| {
        d.set_server_status(ws, status);
        cx.notify();
    });
}

/// The resume ended while the workspace is unlocked (the unlock it
/// started in, or a later one: no other resume ran meanwhile).
fn apply(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    mut record: opnterm_core::server_session::ServerSessionRecord,
    client: Arc<Client>,
    r: Result<Option<Session>, SyncError>,
    cx: &mut App,
) {
    let status = match r {
        Ok(Some(session)) => {
            record.refresh_token = session.refresh_token.clone();
            let saved = data.update(cx, |d, _| d.save_server_session(ws, &record));
            if saved.is_ok() {
                ServerSessions::insert(ws, LiveSession::new(client, session), cx);
                ServerStatus::SignedIn
            } else {
                // The new token could not be stored: end that session
                // rather than keep one this computer cannot resume.
                drop(spawn_async(
                    cx,
                    async move { logout(&client, &session).await },
                ));
                ServerStatus::SignedOut
            }
        }
        Ok(None) => {
            let _ = data.update(cx, |d, _| d.clear_server_session(ws));
            ServerStatus::SignedOut
        }
        Err(_) => ServerStatus::Offline,
    };
    set_status(data, ws, status, cx);
}

/// The resume ended while the workspace is locked: its new refresh token
/// cannot be stored (the vault is locked), and the stored one is used up.
/// End the new session on the server; the next unlock finds the stored
/// token refused and shows the workspace as signed out.
fn stale(client: Arc<Client>, r: Result<Option<Session>, SyncError>, cx: &mut App) {
    if let Ok(Some(session)) = r {
        drop(spawn_async(
            cx,
            async move { logout(&client, &session).await },
        ));
    }
}
