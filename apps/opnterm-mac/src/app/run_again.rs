// SPDX-License-Identifier: GPL-3.0-or-later
//! Run again from the run history (#108), for what needs the window:
//! a Docker or Services action is done in that host's Docker or Services
//! tab (opened if need be, the action waiting until it lists), a tunnel
//! starts the host's forwards, and a snippet is typed into a terminal tab
//! on each host (an open, connected one, else a new one once it connects).

use std::collections::{BTreeMap, HashSet};

use gpui::{AppContext, Context};
use opnterm_core::ids::{HostId, SnippetId, WorkspaceId};
use opnterm_core::run_book::AgainPlan;
use opnterm_core::run_history::Again;
use opnterm_core::snippets::{SendPlan, placeholders, render, to_wire};
use opnterm_state::{TabId, TabKind};
use opnterm_ui::ConfirmDialog;
use opnterm_ui::runs_view::RunsEvent;

use super::Shell;

/// A snippet to type into a tab once it connects.
pub(super) struct TypeLater {
    pub bytes: Vec<u8>,
    pub name: String,
    pub snippet: Option<SnippetId>,
}

impl Shell {
    pub(super) fn runs_event(&mut self, ev: &RunsEvent, cx: &mut Context<Self>) {
        let RunsEvent::Again(plan) = ev;
        match plan.clone() {
            AgainPlan::Snippet {
                workspace,
                snippet,
                hosts,
            } => self.snippet_again(workspace, snippet, hosts, cx),
            AgainPlan::Confirm {
                workspace,
                host,
                again,
                ..
            } => self.action_again(workspace, host, again, cx),
            // The Runs tab does these itself.
            AgainPlan::Script { .. }
            | AgainPlan::SaveConfigs { .. }
            | AgainPlan::Schedule { .. } => {}
        }
    }

    fn action_again(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        again: Again,
        cx: &mut Context<Self>,
    ) {
        match again {
            Again::Container { .. } | Again::Project { .. } | Again::Prune { .. } => {
                self.open_docker(workspace, host, cx);
                let view = self
                    .tool_tab(TabKind::Docker(host), cx)
                    .and_then(|t| self.content.docker.get(&t).cloned());
                if let Some(v) = view {
                    v.update(cx, |v, cx| v.queue_again(again, cx));
                }
            }
            Again::Service { unit, action } => {
                self.open_services(workspace, host, cx);
                let view = self
                    .tool_tab(TabKind::Services(host), cx)
                    .and_then(|t| self.content.services.get(&t).cloned());
                if let Some(v) = view {
                    v.update(cx, |v, cx| v.queue_again(unit, action, cx));
                }
            }
            Again::Tunnel => self.start_tunnel(workspace, host, cx),
            // ServerTunnels is done by the Runs tab; the rest have no Run
            // again.
            _ => {}
        }
        cx.notify();
    }

    fn tool_tab(&self, kind: TabKind, cx: &gpui::App) -> Option<TabId> {
        self.workbench
            .read(cx)
            .tabs()
            .find(|t| t.kind == kind)
            .map(|t| t.id)
    }

    /// Asks for the snippet's values (or whether to send it), then types it
    /// on each host.
    fn snippet_again(
        &mut self,
        workspace: WorkspaceId,
        snippet: SnippetId,
        hosts: Vec<HostId>,
        cx: &mut Context<Self>,
    ) {
        let Some(sn) = self
            .data
            .read(cx)
            .snippets(workspace)
            .iter()
            .find(|s| s.id == snippet)
            .cloned()
        else {
            return;
        };
        let names: Vec<String> = {
            let d = self.data.read(cx);
            let snap = d.snapshot(workspace);
            hosts
                .iter()
                .filter_map(|h| snap.and_then(|s| s.hosts.iter().find(|x| x.id == *h)))
                .map(|h| h.name.clone())
                .collect()
        };
        let this = cx.weak_entity();
        let vars = placeholders(&sn.body);
        let (body, name) = (sn.body.clone(), sn.name.clone());
        let send = move |values: &BTreeMap<String, String>, cx: &mut gpui::App| {
            let Ok(text) = render(&body, values) else {
                return Err("A value is missing.".to_string());
            };
            let (name, hosts) = (name.clone(), hosts.clone());
            this.update(cx, |shell, cx| {
                shell.type_on_hosts(workspace, &hosts, &name, Some(snippet), &text, cx)
            })
            .map_err(|_| "The window is gone.".to_string())
        };
        if vars.is_empty() {
            let title = format!(
                "Send \u{201c}{}\u{201d} to {} again?",
                sn.name,
                names.join(", ")
            );
            let view = cx.new(|cx| {
                ConfirmDialog::new(
                    title,
                    "Each host gets a terminal tab (an open one if there is one) and receives \
                     the commands as if you typed them.",
                    "Send",
                    move |cx| send(&BTreeMap::new(), cx),
                    cx,
                )
                .safe()
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        } else {
            let view = cx.new(|cx| {
                opnterm_ui::snippet_dialogs::VariablesDialog::new(
                    &sn.name,
                    vars,
                    move |values, cx| {
                        let _ = send(&values, cx);
                    },
                    cx,
                )
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        }
    }

    /// Types `text` into a connected terminal tab on each host, opening
    /// one where there is none (typed once it connects).
    fn type_on_hosts(
        &mut self,
        workspace: WorkspaceId,
        hosts: &[HostId],
        name: &str,
        snippet: Option<SnippetId>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let bytes = to_wire(text);
        let mut now = Vec::new();
        for host in hosts {
            let open = self
                .host_tabs
                .iter()
                .filter(|(t, h)| {
                    h.workspace == workspace
                        && h.host == *host
                        && h.run.is_none()
                        && self.connected_tabs.contains(t)
                        && self.content.terminals.contains_key(t)
                })
                .map(|(t, _)| *t)
                .min_by_key(|t| t.0);
            if let Some(t) = open {
                now.push(t);
                continue;
            }
            let before: HashSet<TabId> = self.host_tabs.keys().copied().collect();
            self.open_host(workspace, *host, cx);
            let new = self.host_tabs.keys().find(|t| !before.contains(t)).copied();
            if let Some(t) = new {
                self.type_later.insert(
                    t,
                    TypeLater {
                        bytes: bytes.clone(),
                        name: name.to_string(),
                        snippet,
                    },
                );
            }
        }
        if !now.is_empty() {
            let plan = SendPlan {
                send_to: now,
                skipped_disconnected: 0,
                needs_confirm: false,
            };
            self.send_to_tabs(&plan, bytes, (name, snippet), cx);
        }
        cx.notify();
    }

    /// Tab `tab` connected: types what waited for it.
    pub(super) fn type_waiting(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(command) = self.pending_quick.remove(&tab)
            && let Some(view) = self.content.terminals.get(&tab)
        {
            view.update(cx, |v, _| v.run_quick_action(&command));
        }
        self.nmap_connected(tab, cx);
        let Some(w) = self.type_later.remove(&tab) else {
            return;
        };
        let plan = SendPlan {
            send_to: vec![tab],
            skipped_disconnected: 0,
            needs_confirm: false,
        };
        self.send_to_tabs(&plan, w.bytes, (&w.name, w.snippet), cx);
    }
}
