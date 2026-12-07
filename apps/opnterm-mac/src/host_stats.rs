// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar's host figures: the command runs on the terminal tab's
//! own SSH connection (no second sign-in), on the tokio runtime, and the
//! output goes back to the tab on the main thread.

use std::sync::Weak;
use std::time::Duration;

use gpui::App;
use opnterm_connect::Client;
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
