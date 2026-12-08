// SPDX-License-Identifier: GPL-3.0-or-later
//! Tabs that run on the server (#116): what closing one, or quitting, does
//! with its session there. Settings > Terminal > "When I close a server
//! tab" ends it, keeps it running or asks ([`opnterm_sync::server_tabs`]);
//! a session that runs tmux keeps running and the window says so; a tab's
//! right-click menu chooses for that tab.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_state::AppData;
use opnterm_state::TabId;
use opnterm_sync::server_tabs::LIMIT_NO_LIST;
use opnterm_sync::server_tabs::{
    CloseServerTab, OnClose, REATTACH, START_NEW, detached_for, kept_tmux_text, on_close,
    reattach_text,
};
use opnterm_ui::server_close::{LimitPanel, ServerCloseDialog};
use opnterm_ui::terminal_view::INITIAL_SIZE;
use opnterm_ui::{AppSettings, ServerSessions};

use super::{HostTab, Shell};
use crate::runtime::Runtime;

/// How long opening a host waits for the server's list of sessions.
const OFFER_WAIT: Duration = Duration::from_secs(4);
/// How long quitting waits for the server to end sessions.
const QUIT_WAIT: Duration = Duration::from_secs(3);

/// What the window remembers about closing server tabs.
#[derive(Default)]
pub(super) struct ServerTabs {
    /// A choice from a tab's menu ("Close and end session": true, "Close,
    /// keep running": false), used once when the tab closes.
    pub chosen: HashMap<TabId, bool>,
    /// Quitting asked about the open tabs' sessions: the answer (end them).
    pub quit_answer: Option<bool>,
    /// Tabs whose next connection doesn't go through the server ("Connect
    /// from this device" at the session limit).
    pub direct_once: HashSet<TabId>,
}

/// Ends session `id` of workspace `ws`'s account on the server, in the
/// background. Nothing to do when the account isn't signed in (the server
/// ends the session once nobody attaches).
pub(super) fn end_on_server(data: &Entity<AppData>, ws: WorkspaceId, id: uuid::Uuid, cx: &App) {
    let Some((client, shared)) = ServerSessions::live_for(data, ws, cx) else {
        return;
    };
    cx.global::<Runtime>().spawn(async move {
        let _ = opnterm_sync::end_server_session(&client, &shared, id).await;
    });
}

impl Shell {
    /// The name of a host tab's host, for what the window says.
    fn host_name(&self, ht: &HostTab, cx: &App) -> String {
        self.data
            .read(cx)
            .snapshot(ht.workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == ht.host))
            .or_else(|| self.quick_hosts.get(&ht.host))
            .map_or_else(|| "The host".to_string(), |h| h.name.clone())
    }

    /// Host tabs that just closed. Those attached to a session on the
    /// server end it, keep it or ask, as set.
    pub(super) fn server_tabs_closed(
        &mut self,
        closed: Vec<(TabId, HostTab)>,
        cx: &mut Context<Self>,
    ) {
        let setting = AppSettings::get(cx).close_server_tab;
        for (tab, ht) in closed {
            let chosen = self.server_tabs.chosen.remove(&tab);
            let Some(id) = ht.server else { continue };
            let what = match chosen {
                Some(true) => OnClose::End,
                Some(false) => OnClose::Keep,
                None => on_close(setting, ht.tmux.is_some()),
            };
            match what {
                OnClose::End => end_on_server(&self.data, ht.workspace, id, cx),
                OnClose::Keep => {}
                OnClose::KeepTmux => {
                    let data = self.data.clone();
                    let ws = ht.workspace;
                    let end: Rc<dyn Fn(&mut App)> =
                        Rc::new(move |cx: &mut App| end_on_server(&data, ws, id, cx));
                    let text = kept_tmux_text(&self.host_name(&ht, cx));
                    self.toast
                        .update(cx, |t, cx| t.show(text, Some(("End it", end)), cx));
                }
                OnClose::Ask => self.ask_server_close(&ht, id, cx),
            }
        }
        self.server_tabs
            .chosen
            .retain(|t, _| self.workbench.read(cx).tab(*t).is_some());
    }

    fn ask_server_close(&mut self, ht: &HostTab, id: uuid::Uuid, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let ws = ht.workspace;
        let host = self.host_name(ht, cx);
        let view = cx.new(|cx| {
            ServerCloseDialog::new(
                &host,
                move |end, remember, cx| {
                    if end {
                        end_on_server(&data, ws, id, cx);
                    }
                    if remember {
                        AppSettings::update(cx, |s| {
                            s.close_server_tab = if end {
                                CloseServerTab::End
                            } else {
                                CloseServerTab::Keep
                            }
                        });
                    }
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// A tab's menu: close it, ending its session on the server (`end`) or
    /// keeping it running, whatever the setting.
    pub(super) fn close_tab_choosing(&mut self, tab: TabId, end: bool, cx: &mut Context<Self>) {
        self.server_tabs.chosen.insert(tab, end);
        self.workbench.update(cx, |w, cx| {
            w.request_close(tab);
            cx.notify();
        });
    }

    /// The open tabs' sessions on the server: those quitting ends (per the
    /// setting, or the answer to the question), and how many keep running
    /// for tmux.
    fn quit_sessions(&self, end: bool) -> (Vec<(WorkspaceId, uuid::Uuid)>, usize) {
        let mut ending = Vec::new();
        let mut tmux = 0;
        for ht in self.host_tabs.values() {
            let Some(id) = ht.server else { continue };
            if ht.tmux.is_some() {
                tmux += 1;
            } else if end {
                ending.push((ht.workspace, id));
            }
        }
        (ending, tmux)
    }

    /// Before quitting: ends the open tabs' sessions on the server as set,
    /// waiting a moment for the server. `false`: it asked first (Ask each
    /// time), and quits once answered.
    pub(super) fn server_sessions_before_quit(&mut self, cx: &mut Context<Self>) -> bool {
        let setting = AppSettings::get(cx).close_server_tab;
        let end = match (setting, self.server_tabs.quit_answer) {
            (_, Some(answer)) => answer,
            (CloseServerTab::End, None) => true,
            (CloseServerTab::Keep, None) => false,
            (CloseServerTab::Ask, None) => {
                let (asked, _) = self.quit_sessions(true);
                if asked.is_empty() {
                    false
                } else {
                    self.ask_before_quit(asked.len(), cx);
                    return false;
                }
            }
        };
        let (mut ending, _) = self.quit_sessions(end);
        // Ended on the Server page, waiting for Undo: end them now (#117).
        ending.extend(opnterm_ui::server_close::PendingEnds::drain(cx));
        self.end_now(ending, cx);
        true
    }

    fn ask_before_quit(&mut self, n: usize, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let body = opnterm_sync::server_tabs::quit_ask_text(n);
        let view = cx.new(|cx| {
            ServerCloseDialog::new(
                "",
                move |end, remember, cx| {
                    if remember {
                        AppSettings::update(cx, |s| {
                            s.close_server_tab = if end {
                                CloseServerTab::End
                            } else {
                                CloseServerTab::Keep
                            }
                        });
                    }
                    let _ = this.update(cx, |shell, cx| {
                        shell.server_tabs.quit_answer = Some(end);
                        shell.quit_now(cx);
                    });
                },
                cx,
            )
            .with_text("Quit OpnTerm?", body, "Keep running", "End and quit")
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Ends `sessions` on the server and waits for it (a few seconds at
    /// most), so they end before the app does.
    fn end_now(&self, sessions: Vec<(WorkspaceId, uuid::Uuid)>, cx: &App) {
        let calls: Vec<_> = sessions
            .into_iter()
            .filter_map(|(ws, id)| {
                ServerSessions::live_for(&self.data, ws, cx).map(|(c, s)| (c, s, id))
            })
            .collect();
        if calls.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        cx.global::<Runtime>().spawn(async move {
            let ends = calls
                .iter()
                .map(|(client, shared, id)| opnterm_sync::end_server_session(client, shared, *id));
            let _ = tokio::time::timeout(QUIT_WAIT, futures::future::join_all(ends)).await;
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(QUIT_WAIT + Duration::from_millis(500));
    }

    /// Host tab `tab` is about to connect to `host` for the first time: if
    /// the host runs on the server and has a terminal there nobody is
    /// attached to, asks whether to attach to it or start a new one, then
    /// connects (#116). Asking the server takes a few seconds at most.
    pub(super) fn offer_detached(
        &mut self,
        tab: TabId,
        ws: WorkspaceId,
        host: HostId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let on = self
            .plan_for(ws, host, cx)
            .is_ok_and(|p| p.settings.server_sessions.value.is_on());
        let live = ServerSessions::live_for(&self.data, ws, cx);
        let (Some((client, shared)), true) = (live, on) else {
            self.start_remote(tab, INITIAL_SIZE, cx);
            return;
        };
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let list = tokio::time::timeout(
                        OFFER_WAIT,
                        opnterm_sync::running_server_sessions(&client, &shared),
                    )
                    .await;
                    match list {
                        Ok(Ok(list)) => detached_for(&list, host.0).map(|r| (r.id, r.started)),
                        _ => None,
                    }
                },
                move |found, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        if shell.workbench.read(cx).tab(tab).is_none() {
                            return;
                        }
                        match found {
                            Some((id, started)) => shell.ask_attach(tab, id, started, &name, cx),
                            None => shell.start_remote(tab, INITIAL_SIZE, cx),
                        }
                    });
                },
            )
            .detach();
    }

    fn ask_attach(
        &mut self,
        tab: TabId,
        id: uuid::Uuid,
        started: i64,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let (title, body) = reattach_text(name, &opnterm_state::clock(started * 1000));
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ServerCloseDialog::new(
                name,
                move |attach, _, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        if attach && let Some(ht) = shell.host_tabs.get_mut(&tab) {
                            ht.server = Some(id);
                        }
                        if shell.workbench.read(cx).tab(tab).is_some() {
                            shell.start_remote(tab, INITIAL_SIZE, cx);
                        }
                    });
                },
                cx,
            )
            .with_text(title, body, START_NEW, REATTACH)
            .plain()
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The server refused tab `tab` at the session limit (#116): its
    /// banner lists the account's sessions, to end one and connect.
    pub(super) fn at_limit(
        &mut self,
        tab: TabId,
        plan: &opnterm_state::ConnectPlan,
        why: String,
        cx: &mut Context<Self>,
    ) {
        let ws = plan.host.workspace;
        let host = plan.host.name.clone();
        let Some((client, shared)) = ServerSessions::live_for(&self.data, ws, cx) else {
            return;
        };
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    tokio::time::timeout(
                        OFFER_WAIT,
                        opnterm_sync::running_server_sessions(&client, &shared),
                    )
                    .await
                },
                move |list, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        let Some(view) = shell.content.terminals.get(&tab).cloned() else {
                            return;
                        };
                        let panel = match list {
                            Ok(Ok(list)) => {
                                let data = shell.data.read(cx);
                                let snap = data.snapshot(ws);
                                LimitPanel::new(&list, &host, |id| {
                                    snap.and_then(|s| s.hosts.iter().find(|h| h.id.0 == id))
                                        .map(|h| h.name.clone())
                                })
                            }
                            _ => LimitPanel {
                                title: why.clone(),
                                body: LIMIT_NO_LIST.into(),
                                ..LimitPanel::default()
                            },
                        };
                        view.update(cx, |v, cx| v.set_limit(Some(panel), cx));
                    });
                },
            )
            .detach();
    }

    /// The limit banner's End: ends `ids` on the server, then connects the
    /// tab (which shows the banner again if it's still at the limit).
    pub(super) fn end_then_connect(
        &mut self,
        tab: TabId,
        ids: Vec<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.host_tabs.get(&tab).map(|h| h.workspace) else {
            return;
        };
        let Some((client, shared)) = ServerSessions::live_for(&self.data, ws, cx) else {
            return;
        };
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let ends = ids
                        .iter()
                        .map(|id| opnterm_sync::end_server_session(&client, &shared, *id));
                    let done = futures::future::join_all(ends).await;
                    done.into_iter()
                        .find_map(Result::err)
                        .map(|e| e.user_message())
                },
                move |failed, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        let Some(view) = shell.content.terminals.get(&tab).cloned() else {
                            return;
                        };
                        if let Some(why) = failed {
                            shell.toast.update(cx, |t, cx| t.show(why, None, cx));
                        }
                        let size = view.read(cx).size();
                        shell.start_remote(tab, size, cx);
                    });
                },
            )
            .detach();
    }

    /// Quits, after ending the open tabs' sessions on the server as set.
    pub(super) fn quit_now(&mut self, cx: &mut Context<Self>) {
        if self.server_sessions_before_quit(cx) {
            cx.quit();
        }
    }
}
