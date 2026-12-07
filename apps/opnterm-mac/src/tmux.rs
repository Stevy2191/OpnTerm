// SPDX-License-Identifier: GPL-3.0-or-later
//! The server side of a tmux tab: commands run over the tab's own SSH
//! connection on the tokio runtime and report back on the main thread; or,
//! for a host that runs on the server, on a Files session there
//! ([`ServerTmux`]).

use std::sync::Arc;

use gpui::App;
use opnterm_connect::Client;
use opnterm_ui::{RemoteTmux, RunDone};
use tokio::sync::Mutex;

use crate::runtime::Runtime;

/// A signed-in SSH connection for one tmux tab.
pub struct AppTmux {
    pub client: Arc<Mutex<Option<Client>>>,
}

impl RemoteTmux for AppTmux {
    fn run(&self, command: String, cx: &mut App, done: RunDone) {
        let client = self.client.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let guard = client.lock().await;
                    let Some(c) = guard.as_ref() else {
                        return Err("disconnected".to_string());
                    };
                    let out = c.exec_output(&command).await.map_err(|e| e.to_string())?;
                    Ok((
                        String::from_utf8_lossy(&out.stdout).into_owned(),
                        out.status,
                    ))
                },
                move |r, cx| done(r, cx),
            )
            .detach();
    }

    fn close(&self, cx: &mut App) {
        let client = self.client.clone();
        cx.global::<Runtime>().spawn(async move {
            if let Some(c) = client.lock().await.take() {
                c.close().await;
            }
        });
    }
}

type ServerClient = opnterm_sync::ServerClient<opnterm_sync::HttpTransport>;

/// A tmux tab for a host that runs on the server: commands run on a Files
/// session the server keeps for the tab (its SSH connection to the host),
/// so a host only the server reaches works too. Closing the tab ends it.
pub struct ServerTmux {
    pub client: Arc<ServerClient>,
    pub shared: opnterm_sync::SharedSession,
    pub session: uuid::Uuid,
}

impl RemoteTmux for ServerTmux {
    fn run(&self, command: String, cx: &mut App, done: RunDone) {
        let (client, shared, id) = (self.client.clone(), self.shared.clone(), self.session);
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    opnterm_sync::server_session_exec(&client, &shared, id, &command)
                        .await
                        .map(|out| (out.stdout, out.status))
                        .map_err(|e| e.user_message())
                },
                move |r, cx| done(r, cx),
            )
            .detach();
    }

    fn close(&self, cx: &mut App) {
        let (client, shared, id) = (self.client.clone(), self.shared.clone(), self.session);
        cx.global::<Runtime>().spawn(async move {
            let _ = opnterm_sync::end_server_session(&client, &shared, id).await;
        });
    }
}
