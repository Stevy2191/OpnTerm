// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's tab, and running its command: in a new terminal here or
//! on an SSH host, typed only once nmap is known to be there.

use std::path::Path;

use super::*;
use opnterm_core::nmap::{
    LOCAL_FOLDERS, PROBE_COMMAND, Probe, ShellKind, check_typed, find_local, install_command,
    local_os, parse_probe,
};
use opnterm_state::nmap_form::RunFrom;
use opnterm_ui::{NmapEvent, NmapView};

fn folders() -> Vec<&'static Path> {
    LOCAL_FOLDERS.iter().map(Path::new).collect()
}

/// What to do once a host said whether it has nmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Type,
    Say(Probe),
    /// The tab was closed or lost its connection meanwhile.
    Nothing,
}

fn after_probe(probe: Probe, tab_open: bool) -> Next {
    match probe {
        _ if !tab_open => Next::Nothing,
        Probe::Found => Next::Type,
        missing => Next::Say(missing),
    }
}

/// Whether a tab starts in tmux and what it types first, from its host's
/// settings. A `plain` tab gets a bare login shell: a scan's command must
/// not land in a program that already runs.
fn login((tmux, startup): (bool, Option<Vec<u8>>), plain: bool) -> (bool, Option<Vec<u8>>) {
    if plain {
        (false, None)
    } else {
        (tmux, startup)
    }
}

/// How this computer's nmap is written: by name, or on Windows with its
/// folder when it is not on the PATH (its installer may leave it out).
fn local_program() -> String {
    let path = std::env::var_os("PATH");
    if !cfg!(windows) || find_local(path.as_deref(), &[]).is_some() {
        return "nmap".into();
    }
    find_local(None, &folders())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "nmap".into())
}

impl Shell {
    /// Shows the Nmap tab (one per window), with `target` filled in when
    /// given.
    pub(super) fn open_nmap(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_nmap()));
        let Some((tab, _)) = opened else { return };
        let view = match self.content.nmap.get(&tab) {
            Some(v) => v.clone(),
            None => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let shell = resolve_shell(std::env::var("SHELL").ok().as_deref());
                let kind = ShellKind::of(&shell);
                let view = cx.new(|cx| NmapView::new(data, modals, kind, local_program, cx));
                let sub = cx.subscribe(&view, |this: &mut Shell, _, ev: &NmapEvent, cx| {
                    let NmapEvent::Run { from, command } = ev;
                    this.run_nmap(*from, command.clone(), cx);
                });
                self.subscriptions.insert(tab, sub);
                Rc::make_mut(&mut self.content)
                    .nmap
                    .insert(tab, view.clone());
                view
            }
        };
        if let Some(target) = target {
            view.update(cx, |v, cx| v.set_target(target, cx));
        }
        cx.notify();
    }

    fn run_nmap(&mut self, from: RunFrom, command: String, cx: &mut Context<Self>) {
        // The page checked it already; this is where it becomes keystrokes.
        if check_typed(&command).is_err() {
            return;
        }
        match from {
            RunFrom::ThisComputer => self.run_nmap_here(command, cx),
            RunFrom::Host {
                workspace, host, ..
            } => self.run_nmap_on(workspace, host, command, cx),
        }
    }

    fn run_nmap_here(&mut self, command: String, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    tokio::task::spawn_blocking(|| {
                        let path = std::env::var_os("PATH");
                        match find_local(path.as_deref(), &folders()) {
                            Some(_) => Probe::Found,
                            None => Probe::Missing(local_os()),
                        }
                    })
                    .await
                    .unwrap_or(Probe::NoShell)
                },
                move |probe, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        if probe != Probe::Found {
                            let name = opnterm_ui::nmap_view::this_computer();
                            shell.nmap_missing(name.into(), probe, cx);
                            return;
                        }
                        let mut tab = None;
                        shell.update(cx, |w| {
                            tab = Some(w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string()))
                        });
                        if let Some(tab) = tab {
                            // Typed when its shell starts.
                            shell.pending_quick.insert(tab, command);
                        }
                        cx.notify();
                    });
                },
            )
            .detach();
    }

    /// A new terminal on the host (held by an approval rule as any other),
    /// with the command waiting for it to connect.
    fn run_nmap_on(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        command: String,
        cx: &mut Context<Self>,
    ) {
        let item = opnterm_ui::approvals::Item::new(
            workspace,
            host,
            opnterm_proto::approvals::ActionKind::Terminal,
            "Run nmap",
        )
        .text(&command);
        let this = cx.weak_entity();
        let data = self.data.clone();
        opnterm_ui::approvals::guard(&data, vec![item], cx, move |ids, cx| {
            let ids = ids.to_vec();
            let _ = this.update(cx, |shell, cx| {
                let how = Opening {
                    plain: true,
                    approval: ids,
                    ..Opening::default()
                };
                // Not when it failed at once (a locked workspace, say).
                if let Some(tab) = shell.open_host_now(workspace, host, how, cx)
                    && shell.starting.contains(&tab)
                {
                    shell.pending_nmap.insert(tab, command);
                }
            });
            // Reported once the tab connects.
            false
        });
    }

    /// The tab connected: when a scan waits for it, asks the host whether
    /// it has nmap, over the tab's own connection, and types the command
    /// only then.
    pub(super) fn nmap_connected(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(command) = self.pending_nmap.remove(&tab) else {
            return;
        };
        let Some(view) = self.content.terminals.get(&tab).cloned() else {
            return;
        };
        let this = cx.weak_entity();
        let Some(exec) = view.read(cx).remote_exec() else {
            self.nmap_answer(tab, &view, command, Probe::NoShell, cx);
            return;
        };
        exec.run(
            PROBE_COMMAND,
            cx,
            Box::new(move |result, cx| {
                let probe = result.map_or(Probe::NoShell, |(out, _)| parse_probe(&out));
                let _ = this.update(cx, |shell, cx| {
                    shell.nmap_answer(tab, &view, command, probe, cx)
                });
            }),
        );
    }

    fn nmap_answer(
        &mut self,
        tab: TabId,
        view: &Entity<TerminalView>,
        command: String,
        probe: Probe,
        cx: &mut Context<Self>,
    ) {
        let open = self.content.terminals.get(&tab) == Some(view) && !view.read(cx).is_closed();
        match after_probe(probe, open) {
            Next::Type => view.update(cx, |v, _| v.run_quick_action(&command)),
            Next::Say(probe) => {
                let name = self
                    .plan(tab, cx)
                    .map_or_else(|_| "The host".into(), |p| p.host.name);
                self.nmap_missing(name.clone(), probe, cx);
                let body = match probe {
                    Probe::Missing(os) => match install_command(os) {
                        Some(c) => format!("Nothing was run. To install nmap there, run: {c}"),
                        None => "Nothing was run. Get nmap from https://nmap.org/download".into(),
                    },
                    _ => "Nothing was run.".into(),
                };
                let this = cx.weak_entity();
                let dialog = cx.new(|cx| {
                    ConfirmDialog::new(
                        opnterm_ui::nmap_view::missing_text(&name, probe),
                        body,
                        "Back to Nmap",
                        move |cx| {
                            this.update(cx, |shell, cx| shell.open_nmap(None, cx))
                                .map_err(|_| "The window is gone.".to_string())
                        },
                        cx,
                    )
                    .safe()
                });
                self.modals.update(cx, |m, cx| m.show(dialog, cx));
            }
            Next::Nothing => {}
        }
        cx.notify();
    }

    /// Says on the Nmap page that `name` cannot run nmap.
    fn nmap_missing(&mut self, name: String, probe: Probe, cx: &mut Context<Self>) {
        for v in self.content.nmap.values() {
            v.update(cx, |v, cx| v.show_missing(name.clone(), probe, cx));
        }
    }

    /// `plan` as `tab` uses it: a scan's tab gets a bare login shell.
    pub(super) fn plan_for_tab(&self, tab: TabId, mut plan: ConnectPlan) -> ConnectPlan {
        let plain = self.host_tabs.get(&tab).is_some_and(|h| h.plain);
        (plan.tmux, plan.startup) = login((plan.tmux, plan.startup.take()), plain);
        plan
    }
}

#[cfg(test)]
mod tests {
    use opnterm_core::nmap::{Os, Probe};

    use super::*;

    #[test]
    fn only_a_found_nmap_is_typed() {
        let missing = Probe::Missing(Os::Debian);
        assert_eq!(after_probe(Probe::Found, true), Next::Type);
        assert_eq!(after_probe(missing, true), Next::Say(missing));
        assert_eq!(after_probe(Probe::NoShell, true), Next::Say(Probe::NoShell));
        for p in [Probe::Found, missing, Probe::NoShell] {
            assert_eq!(after_probe(p, false), Next::Nothing);
        }
    }

    #[test]
    fn plain_tabs_skip_tmux() {
        assert_eq!(login((true, Some(b"top\r".to_vec())), true), (false, None));
        let own = (true, Some(b"top\r".to_vec()));
        assert_eq!(login(own.clone(), false), own);
    }
}
