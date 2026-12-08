// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar's host figures: the command runs on the terminal tab's
//! own SSH connection (no second sign-in), or, for a tab that runs on the
//! server, on the server's session through its exec endpoint (#115); on the
//! tokio runtime, and the output goes back to the tab on the main thread.

use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui::App;
use opnterm_connect::Client;
use opnterm_sync::{HttpTransport, ServerClient, SharedSession};
use opnterm_ui::{RemoteExec, RunDone};

use crate::runtime::Runtime;

/// How long one run may take before it counts as failed.
const EXEC_WAIT: Duration = Duration::from_secs(10);

/// A terminal tab's SSH connection. Weak: the session closes it when it
/// ends, and a run after that fails at once.
pub struct TabExec {
    pub connection: Weak<Client>,
}

impl RemoteExec for TabExec {
    fn run(&self, command: &'static str, cx: &mut App, done: RunDone) {
        let connection = self.connection.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let Some(client) = connection.upgrade() else {
                        return Err("disconnected".to_string());
                    };
                    match tokio::time::timeout(EXEC_WAIT, client.exec_output(command)).await {
                        Ok(Ok(out)) => Ok((
                            String::from_utf8_lossy(&out.stdout).into_owned(),
                            out.status,
                        )),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(_) => Err("timed out".to_string()),
                    }
                },
                move |r, cx| done(r, cx),
            )
            .detach();
    }
}

/// A tab whose session runs on the server: the command runs there, on the
/// same SSH connection, through `POST /v1/server-sessions/running/{id}/exec`.
/// A server too old for it fails each run, and the tab stops asking after
/// three failures, showing nothing.
pub struct ServerExec {
    pub client: Arc<ServerClient<HttpTransport>>,
    pub shared: SharedSession,
    pub session: uuid::Uuid,
}

impl RemoteExec for ServerExec {
    fn run(&self, command: &'static str, cx: &mut App, done: RunDone) {
        let (client, shared, id) = (self.client.clone(), self.shared.clone(), self.session);
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let run = opnterm_sync::server_session_exec(&client, &shared, id, command);
                    match tokio::time::timeout(EXEC_WAIT, run).await {
                        Ok(Ok(out)) => Ok((out.stdout, out.status)),
                        Ok(Err(e)) => Err(e.user_message()),
                        Err(_) => Err("timed out".to_string()),
                    }
                },
                move |r, cx| done(r, cx),
            )
            .detach();
    }
}
