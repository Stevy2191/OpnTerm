// SPDX-License-Identifier: GPL-3.0-or-later
//! The server side of a tmux tab: commands run over the tab's own SSH
//! connection on the tokio runtime and report back on the main thread.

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
