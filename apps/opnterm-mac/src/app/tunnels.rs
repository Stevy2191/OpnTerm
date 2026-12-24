// SPDX-License-Identifier: GPL-3.0-or-later
//! Tunnels in the window: starting and stopping a host's port forwards
//! without a terminal tab, following their state, and what the sidebar, the
//! status bar and the tunnels list show. The connecting and reconnecting
//! happen in `opnterm_connect::tunnel`; this side answers its requests for
//! a host's current target, which is how a reconnect sees the vault's state.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::BoxFuture;
use gpui::{AppContext, Context, Subscription, Task, WeakEntity};
use opnterm_connect::{Fetched, TargetSource, TunnelHandle};
use opnterm_core::forward::{TunnelPhase, TunnelReport};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Protocol;
use opnterm_state::{
    ForwardsLine, TabId, forward_mark, quit_confirm_text, tunnel_blocked_text, tunnel_entry,
    tunnel_holds_ports, tunnel_mark, tunnels_line, unsaved_confirm_text,
};
use opnterm_ui::{ConfirmDialog, TunnelMark, TunnelsDialog, TunnelsEvent};
use tokio::sync::oneshot;

use super::{Shell, save_trusted_key};
use crate::connect::{target, with_forwards};
use crate::prompter::GpuiPrompter;
use crate::runtime::Runtime;

/// A host's forwards running with no terminal tab.
struct TunnelRun {
    workspace: WorkspaceId,
    name: String,
    handle: TunnelHandle,
    report: TunnelReport,
    /// Asks the first sign-in's questions; holds a host key the user
    /// trusted then, saved once the handshake has verified it.
    prompter: Arc<GpuiPrompter>,
    /// Follows the tunnel's reports.
    _watch: Task<()>,
    /// Its run history entry (#108), until it stops.
    entry: Option<opnterm_core::run_history::RunEntry>,
}

/// A tunnel about to reconnect asks for its host's current target.
struct TargetRequest {
    workspace: WorkspaceId,
    host: HostId,
    reply: oneshot::Sender<Fetched>,
}

/// The [`TargetSource`] of a tunnel: asks the window.
struct WindowTargets {
    requests: async_channel::Sender<TargetRequest>,
    workspace: WorkspaceId,
    host: HostId,
}

impl TargetSource for WindowTargets {
    fn fetch(&self) -> BoxFuture<'static, Fetched> {
        let (reply, answer) = oneshot::channel();
        let req = TargetRequest {
            workspace: self.workspace,
            host: self.host,
            reply,
        };
        let tx = self.requests.clone();
        Box::pin(async move {
            let closing = || Fetched::Gone("OpnTerm is closing".into());
            if tx.send(req).await.is_err() {
                return closing();
            }
            answer.await.unwrap_or_else(|_| closing())
        })
    }
}

/// The window's tunnels and what it remembers about them.
pub(super) struct Tunnels {
    runs: HashMap<HostId, TunnelRun>,
    requests: async_channel::Sender<TargetRequest>,
    _answers: Task<()>,
    /// The open tunnels list, and its events.
    dialog: Option<WeakEntity<TunnelsDialog>>,
    dialog_events: Option<Subscription>,
    /// Hosts started because of "Start when OpnTerm opens": once per run of
    /// the app, so stopping one keeps it stopped.
    autostarted: HashSet<HostId>,
    /// Workspaces seen unlocked, to notice an unlock.
    unlocked: HashSet<WorkspaceId>,
    /// Terminal tabs to a host whose forwards run as a tunnel: they started
    /// none.
    pub(super) deferring_tabs: HashSet<TabId>,
    /// The user confirmed quitting: closing the window must not ask again.
    quit_confirmed: bool,
}

impl Tunnels {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        let (requests, rx) = async_channel::unbounded::<TargetRequest>();
        let answers = cx.spawn(async move |this, cx| {
            while let Ok(req) = rx.recv().await {
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    let fetched = shell.tunnel_target(req.workspace, req.host, cx);
                    let _ = req.reply.send(fetched);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Tunnels {
            runs: HashMap::new(),
            requests,
            _answers: answers,
            dialog: None,
            dialog_events: None,
            autostarted: HashSet::new(),
            unlocked: HashSet::new(),
            deferring_tabs: HashSet::new(),
            quit_confirmed: false,
        }
    }

    /// A tunnel holds the host's ports (running or retrying): a terminal
    /// tab to it starts no forwards.
    pub(super) fn holds(&self, host: HostId) -> bool {
        self.runs
            .get(&host)
            .is_some_and(|r| tunnel_holds_ports(&r.report))
    }

    /// The status bar text for the tunnels, whichever tab is active.
    pub(super) fn line(&self) -> Option<ForwardsLine> {
        let mut list: Vec<(&str, &TunnelReport)> = self
            .runs
            .values()
            .map(|r| (r.name.as_str(), &r.report))
            .collect();
        list.sort_by(|a, b| a.0.cmp(b.0));
        tunnels_line(&list)
    }

    /// The tab's host's forwards run as a tunnel (so the tab started none).
    pub(super) fn runs_for_tab(&self, tab: TabId, host: HostId) -> bool {
        self.deferring_tabs.contains(&tab) && self.runs.contains_key(&host)
    }

    /// The forwards list of a tab whose host's forwards run as a tunnel.
    pub(super) fn report_for(&self, host: HostId) -> Option<&TunnelReport> {
        self.runs.get(&host).map(|r| &r.report)
    }
}

impl Shell {
    /// The host's current target for a tunnel about to reconnect.
    fn tunnel_target(&self, workspace: WorkspaceId, host: HostId, cx: &gpui::App) -> Fetched {
        let data = self.data.read(cx);
        if data.workspace(workspace).is_none() {
            return Fetched::Gone("its workspace was removed".into());
        }
        if !data.is_unlocked(workspace) {
            return Fetched::Locked;
        }
        let plan = match self.plan_for(workspace, host, cx) {
            Ok(p) => p,
            Err(e) => return Fetched::Gone(e),
        };
        let forwards = opnterm_core::forward::PortForward::active(&plan.host.settings.forwards);
        if plan.host.protocol != Protocol::Ssh || forwards.is_empty() {
            return Fetched::Gone("the host has no SSH port forwards any more".into());
        }
        let dialer = opnterm_ui::networks::dialer(data, &plan);
        Fetched::Target(Box::new(with_forwards(
            target(&plan, None, dialer),
            forwards,
        )))
    }

    /// Runs the host's forwards as a tunnel ("Start tunnels"), unless an
    /// approval rule holds it (#110): then once approved.
    pub(super) fn start_tunnel(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        cx: &mut Context<Self>,
    ) {
        let item = opnterm_ui::approvals::Item::new(
            workspace,
            host,
            opnterm_proto::approvals::ActionKind::Tunnel,
            "Start the tunnels",
        )
        .again(opnterm_core::run_history::Again::Tunnel);
        let this = cx.weak_entity();
        let data = self.data.clone();
        opnterm_ui::approvals::guard(&data, vec![item], cx, move |_, cx| {
            this.update(cx, |shell, cx| shell.start_tunnel_now(workspace, host, cx))
                .is_ok()
        });
    }

    fn start_tunnel_now(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        if self
            .tunnels
            .runs
            .get(&host)
            .is_some_and(|r| r.report.phase.active())
        {
            return;
        }
        let plan = match self.plan_for(workspace, host, cx) {
            Ok(p) => p,
            Err(e) => {
                return self.tunnel_notice(Some(format!("Cannot start the tunnel: {e}.")), cx);
            }
        };
        let forwards = opnterm_core::forward::PortForward::active(&plan.host.settings.forwards);
        if plan.host.protocol != Protocol::Ssh || forwards.is_empty() {
            return self.tunnel_notice(
                Some(format!(
                    "{} has no SSH port forwards to run.",
                    plan.host.name
                )),
                cx,
            );
        }
        // Its forwards run in a terminal tab already: their ports are taken.
        if let Some(tab) = self
            .forward_runs
            .iter()
            .find(|(_, r)| r.host == host)
            .map(|(t, _)| *t)
        {
            let title = self
                .workbench
                .read(cx)
                .tab(tab)
                .map_or_else(String::new, |t| t.title.clone());
            return self.tunnel_notice(Some(tunnel_blocked_text(&plan.host.name, &title)), cx);
        }
        self.tunnel_notice(None, cx);
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let dialer = opnterm_ui::networks::dialer(self.data.read(cx), &plan);
        let first = with_forwards(target(&plan, None, dialer), forwards);
        let source = Arc::new(WindowTargets {
            requests: self.tunnels.requests.clone(),
            workspace,
            host,
        });
        let (handle, run) = opnterm_connect::tunnel(first, prompter.clone(), source);
        cx.global::<Runtime>().spawn(run);
        let mut watch = handle.subscribe();
        let report = watch.borrow_and_update().clone();
        let follow = cx.spawn(async move |this, cx| {
            loop {
                let next = match watch.changed().await {
                    Ok(()) => Some(watch.borrow_and_update().clone()),
                    Err(_) => None,
                };
                let done = next.is_none();
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    shell.tunnel_changed(host, next, cx)
                });
                if done || alive.is_err() {
                    break;
                }
            }
        });
        let entry = opnterm_ui::run_books::tunnel_started(
            &self.data.clone(),
            workspace,
            host,
            "Tunnel",
            &opnterm_core::forward::PortForward::active(&plan.host.settings.forwards),
            cx,
        );
        if let Some(old) = self.tunnels.runs.remove(&host) {
            tunnel_over(old, None, cx);
        }
        self.tunnels.runs.insert(
            host,
            TunnelRun {
                workspace,
                name: plan.host.name.clone(),
                handle,
                report,
                prompter,
                _watch: follow,
                entry: Some(entry),
            },
        );
        self.tunnels_changed(cx);
    }

    /// Stops the host's tunnel (or takes a stopped one off the list).
    pub(super) fn stop_tunnel(&mut self, host: HostId, cx: &mut Context<Self>) {
        // Dropping the handle stops it: listeners, connections, SSH.
        if let Some(run) = self.tunnels.runs.remove(&host) {
            tunnel_over(run, None, cx);
            self.tunnels_changed(cx);
        }
    }

    pub(super) fn tunnels_event(&mut self, ev: &TunnelsEvent, cx: &mut Context<Self>) {
        match *ev {
            TunnelsEvent::Stop(host) => self.stop_tunnel(host, cx),
            TunnelsEvent::Restart(host) => {
                let Some(run) = self.tunnels.runs.get(&host) else {
                    return;
                };
                if run.report.phase.active() {
                    // Waiting to reconnect: try now.
                    run.handle.nudge();
                } else {
                    let ws = run.workspace;
                    if let Some(run) = self.tunnels.runs.remove(&host) {
                        tunnel_over(run, None, cx);
                    }
                    self.start_tunnel(ws, host, cx);
                }
            }
        }
    }

    /// A tunnel reported; `None` once it has finished for good.
    fn tunnel_changed(
        &mut self,
        host: HostId,
        report: Option<TunnelReport>,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let Some(run) = self.tunnels.runs.get_mut(&host) else {
            return;
        };
        if let Some(r) = report {
            run.report = r;
        }
        // The first sign-in may have trusted a new host key: save it, so
        // reconnects (which never ask) know it.
        let keys = run.prompter.take_trusted_keys();
        if !keys.is_empty() {
            save_trusted_key(&data, run.workspace, keys, cx);
        }
        // Stopped for good: its run history entry ends (#108).
        if let TunnelPhase::Stopped { reason } = &run.report.phase
            && let Some(e) = run.entry.take()
        {
            let reason = reason.clone();
            opnterm_ui::run_books::tunnel_stopped(e, reason.as_deref(), cx);
        }
        // Stopped by the user: nothing more to show.
        if run.report.phase == (TunnelPhase::Stopped { reason: None }) {
            self.tunnels.runs.remove(&host);
        }
        self.tunnels_changed(cx);
    }

    /// Refreshes everything that shows the tunnels.
    fn tunnels_changed(&mut self, cx: &mut Context<Self>) {
        let marks: HashMap<HostId, TunnelMark> = self
            .tunnels
            .runs
            .iter()
            .map(|(h, r)| {
                (
                    *h,
                    TunnelMark {
                        mark: tunnel_mark(&r.report),
                        active: r.report.phase.active(),
                    },
                )
            })
            .collect();
        if let Some(dashboard) = self.content.dashboard.clone() {
            let marks = marks.clone();
            dashboard.update(cx, |d, cx| d.set_tunnels(marks, cx));
        }
        self.sidebar.update(cx, |s, cx| s.set_tunnels(marks, cx));
        if let Some(weak) = self.tunnels.dialog.clone() {
            match weak.upgrade() {
                Some(view) => {
                    let entries = self.tunnel_entries();
                    view.update(cx, |d, cx| d.set_entries(entries, cx));
                }
                None => self.tunnels.dialog = None,
            }
        }
        self.refresh_forwards_dialog(cx);
        cx.notify();
    }

    fn tunnel_entries(&self) -> Vec<(HostId, opnterm_state::TunnelEntry)> {
        let mut list: Vec<_> = self
            .tunnels
            .runs
            .iter()
            .map(|(h, r)| (*h, tunnel_entry(&r.name, &r.report)))
            .collect();
        list.sort_by(|a, b| a.1.host_name.cmp(&b.1.host_name));
        list
    }

    /// The tunnels list (the status bar's "2 tunnels").
    pub(super) fn show_tunnels(&mut self, cx: &mut Context<Self>) {
        let entries = self.tunnel_entries();
        let view = cx.new(|cx| TunnelsDialog::new(entries, cx));
        self.tunnels.dialog_events = Some(
            cx.subscribe(&view, |this: &mut Shell, _, ev: &TunnelsEvent, cx| {
                this.tunnels_event(ev, cx)
            }),
        );
        self.tunnels.dialog = Some(view.downgrade());
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn tunnel_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |s, cx| s.set_notice(notice, cx));
    }

    /// The vault data changed: a workspace that was just unlocked starts
    /// its "Start when OpnTerm opens" tunnels (once per run of the app) and
    /// wakes its tunnels waiting to sign in again.
    pub(super) fn data_changed(&mut self, cx: &mut Context<Self>) {
        let (now_unlocked, starts): (Vec<WorkspaceId>, Vec<(WorkspaceId, HostId)>) = {
            let data = self.data.read(cx);
            let unlocked: Vec<WorkspaceId> = data
                .workspaces()
                .iter()
                .map(|w| w.id)
                .filter(|w| data.is_unlocked(*w))
                .collect();
            let fresh: Vec<WorkspaceId> = unlocked
                .iter()
                .copied()
                .filter(|w| !self.tunnels.unlocked.contains(w))
                .collect();
            let starts = fresh
                .iter()
                .filter_map(|w| data.snapshot(*w).map(|s| (*w, s)))
                .flat_map(|(w, s)| {
                    s.hosts
                        .iter()
                        .filter(|h| {
                            h.settings.start_tunnels
                                && h.protocol == Protocol::Ssh
                                && !h.settings.forwards.is_empty()
                        })
                        .map(move |h| (w, h.id))
                        .collect::<Vec<_>>()
                })
                .filter(|(_, h)| !self.tunnels.autostarted.contains(h))
                .collect();
            self.tunnels.unlocked = unlocked.iter().copied().collect();
            (fresh, starts)
        };
        for run in self.tunnels.runs.values() {
            if now_unlocked.contains(&run.workspace) {
                run.handle.nudge();
            }
        }
        // A deleted host's tunnel stops (its workspace is readable).
        let gone: Vec<HostId> = {
            let data = self.data.read(cx);
            self.tunnels
                .runs
                .iter()
                .filter(|(h, r)| {
                    data.snapshot(r.workspace)
                        .is_some_and(|s| !s.hosts.iter().any(|x| x.id == **h))
                })
                .map(|(h, _)| *h)
                .collect()
        };
        for h in gone {
            self.stop_tunnel(h, cx);
        }
        for (w, h) in starts {
            self.tunnels.autostarted.insert(h);
            self.start_tunnel(w, h, cx);
        }
    }

    /// What quitting would stop, as a confirmation; `None` when nothing.
    fn quit_question(&self, cx: &gpui::App) -> Option<(String, String)> {
        let mut names: Vec<&str> = self
            .tunnels
            .runs
            .values()
            .filter(|r| r.report.phase.active())
            .map(|r| r.name.as_str())
            .collect();
        names.sort_unstable();
        let tabs = self
            .forward_runs
            .values()
            .filter(|r| forward_mark(&r.statuses).running())
            .count();
        let stops = quit_confirm_text(&names, tabs);
        match unsaved_confirm_text(&self.unsaved_files(cx), "Quit") {
            None => stops,
            Some((title, body)) => Some((
                title,
                match stops {
                    Some((_, more)) => format!("{body} {more}"),
                    None => body,
                },
            )),
        }
    }

    /// Saves the Host defaults of every open Settings view, so quitting or
    /// closing never drops them (a page with a problem is let go).
    fn flush_settings(&mut self, cx: &mut Context<Self>) {
        let views: Vec<_> = self.content.settings.values().cloned().collect();
        for v in views {
            v.update(cx, |v, cx| {
                v.flush(cx);
            });
        }
    }

    /// Something changed since quitting was confirmed: it asks again.
    pub(super) fn ask_again_before_quit(&mut self) {
        self.tunnels.quit_confirmed = false;
    }

    /// Quit (menu, shortcut): asks first while forwards run or a file is
    /// not saved.
    pub(super) fn request_quit(&mut self, cx: &mut Context<Self>) {
        self.flush_settings(cx);
        match self.quit_question(cx) {
            Some(q) if !self.tunnels.quit_confirmed => self.confirm_quit(q, cx),
            _ => self.quit_now(cx),
        }
    }

    /// The window is closing (which quits): true to let it, false after
    /// asking first.
    pub(super) fn window_closing(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_settings(cx);
        match self.quit_question(cx) {
            Some(q) if !self.tunnels.quit_confirmed => {
                self.confirm_quit(q, cx);
                false
            }
            // The open tabs' sessions on the server end (or it asks).
            _ => self.server_sessions_before_quit(cx),
        }
    }

    fn confirm_quit(&mut self, (title, body): (String, String), cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                "Quit",
                move |cx| {
                    let _ = this.update(cx, |shell, cx| {
                        shell.tunnels.quit_confirmed = true;
                        shell.quit_now(cx);
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }
}

/// A tunnel taken off the list: its run history entry ends, unless it
/// had already (#108).
fn tunnel_over(mut run: TunnelRun, failed: Option<&str>, cx: &mut gpui::App) {
    if let Some(e) = run.entry.take() {
        opnterm_ui::run_books::tunnel_stopped(e, failed, cx);
    }
}
