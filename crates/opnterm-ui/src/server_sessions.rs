// SPDX-License-Identifier: GPL-3.0-or-later
//! The live sessions of unlocked server workspaces (access tokens stay in
//! memory only), and resuming them from the stored refresh token after an
//! unlock.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity, Global};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_state::{
    AppData, ResumeStart, ResumeTracker, ResumeVerdict, ServerStatus, resume_start,
};
use opnterm_sync::{
    HttpTransport, ServerAddress, ServerClient, Session, SyncError, logout, resume_session,
};

use crate::offload::spawn_async;

pub type Client = ServerClient<HttpTransport>;

/// A signed-in server workspace.
pub struct LiveSession {
    pub client: Arc<Client>,
    pub session: Session,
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

    /// Drops every access and refresh token held in memory.
    pub fn clear(cx: &mut App) {
        if let Some(s) = cx.try_global::<ServerSessions>()
            && !s.live.is_empty()
        {
            cx.default_global::<ServerSessions>().live.clear();
        }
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
                    match resume_start(d.server_status(w.id), running(w.id), d.is_unlocked(w.id))
                    {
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
        let record = data.read(cx).server_session(ws).ok().flatten();
        let Some(record) = record else {
            set_status(data, ws, ServerStatus::SignedOut, cx);
            continue;
        };
        let Ok(client) = client_for(&url) else {
            set_status(data, ws, ServerStatus::Offline, cx);
            continue;
        };
        if !cx
            .default_global::<ServerSessions>()
            .resumes
            .start(ws, generation)
        {
            continue;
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
            ServerSessions::insert(ws, LiveSession { client, session }, cx);
            if saved.is_ok() {
                ServerStatus::SignedIn
            } else {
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
        drop(spawn_async(cx, async move { logout(&client, &session).await }));
    }
}
