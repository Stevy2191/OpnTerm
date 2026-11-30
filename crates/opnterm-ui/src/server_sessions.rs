// SPDX-License-Identifier: GPL-3.0-or-later
//! The live sessions of unlocked server workspaces (access tokens stay in
//! memory only), and resuming them from the stored refresh token after an
//! unlock.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity, Global};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_state::{AppData, ServerStatus};
use opnterm_sync::{
    HttpTransport, ServerAddress, ServerClient, Session, SyncError, resume_session,
};

use crate::offload::spawn_async;

pub type Client = ServerClient<HttpTransport>;

/// A signed-in server workspace.
pub struct LiveSession {
    pub client: Arc<Client>,
    pub session: Session,
}

/// Sessions by workspace. Locking clears them.
#[derive(Default)]
pub struct ServerSessions {
    live: HashMap<WorkspaceId, LiveSession>,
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
pub fn resume_sessions(data: &Entity<AppData>, cx: &mut App) {
    let todo: Vec<(WorkspaceId, String)> = {
        let d = data.read(cx);
        d.workspaces()
            .iter()
            .filter_map(|w| match &w.kind {
                WorkspaceKind::Server { url }
                    if d.is_unlocked(w.id) && d.server_status(w.id).is_none() =>
                {
                    Some((w.id, url.clone()))
                }
                _ => None,
            })
            .collect()
    };
    for (ws, url) in todo {
        let record = data.read(cx).server_session(ws).ok().flatten();
        let Some(record) = record else {
            data.update(cx, |d, cx| {
                d.set_server_status(ws, ServerStatus::SignedOut);
                cx.notify();
            });
            continue;
        };
        let client = match client_for(&url) {
            Ok(c) => c,
            Err(_) => {
                data.update(cx, |d, cx| {
                    d.set_server_status(ws, ServerStatus::Offline);
                    cx.notify();
                });
                continue;
            }
        };
        data.update(cx, |d, cx| {
            d.set_server_status(ws, ServerStatus::Connecting);
            cx.notify();
        });
        let token = record.refresh_token.clone();
        let c2 = client.clone();
        let rx = spawn_async(cx, async move { resume_session(&c2, &token).await });
        let data = data.clone();
        cx.spawn(async move |cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = cx.update(|cx| {
                // Locked meanwhile: forget the result (the token was rotated
                // on the server; the next unlock gets "signed out").
                if !data.read(cx).is_unlocked(ws) {
                    return;
                }
                let status = match r {
                    Ok(Some(session)) => {
                        let mut rec = record.clone();
                        rec.refresh_token = session.refresh_token.clone();
                        let saved = data.update(cx, |d, _| d.save_server_session(ws, &rec));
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
                data.update(cx, |d, cx| {
                    d.set_server_status(ws, status);
                    cx.notify();
                });
            });
        })
        .detach();
    }
}
