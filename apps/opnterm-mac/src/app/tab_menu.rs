// SPDX-License-Identifier: GPL-3.0-or-later
//! What the tab row's right-click menu and its + do: name a tab, open it
//! again, connect it again, open a closed one again, and pick what a new
//! tab shows.

use opnterm_core::palette::{Entry, Kind};
use opnterm_ui::PaletteTarget as T;

use super::*;

/// How many closed terminals can be opened again.
const MAX_CLOSED: usize = 20;

/// A terminal that was closed.
pub(super) struct ClosedTab {
    /// Its title, name and color.
    tab: opnterm_state::Tab,
    /// The host it was on (`None`: a shell on this computer).
    host: Option<HostTab>,
}

impl Shell {
    /// Remembers the terminals closed since the last call.
    pub(super) fn keep_closed(&mut self, hosts: &[(TabId, HostTab)], cx: &mut Context<Self>) {
        let closed = self.workbench.update(cx, |w, _| w.take_closed());
        if closed.is_empty() {
            return;
        }
        for tab in closed {
            let host = hosts
                .iter()
                .find(|(t, _)| *t == tab.id)
                .map(|(_, h)| h.clone());
            if host.is_some() || tab.kind == TabKind::Local {
                self.closed_tabs.push(ClosedTab { tab, host });
            }
        }
        let extra = self.closed_tabs.len().saturating_sub(MAX_CLOSED);
        self.closed_tabs.drain(..extra);
        cx.set_global(opnterm_ui::ClosedTabs(self.closed_tabs.len()));
    }

    /// Opens the terminal closed last again, with its name and color. One
    /// whose host is gone (or locked) is passed over.
    pub(super) fn reopen_tab(&mut self, cx: &mut Context<Self>) {
        while let Some(c) = self.closed_tabs.pop() {
            cx.set_global(opnterm_ui::ClosedTabs(self.closed_tabs.len()));
            let Some(h) = c.host else {
                self.open_local_like(&c.tab, cx);
                return;
            };
            if self.find_host(h.workspace, h.host, cx).is_some() {
                let how = Opening {
                    look: Some(c.tab.clone()),
                    ..like(&h, &c.tab)
                };
                self.open_host_how(h.workspace, h.host, how, cx);
                return;
            }
        }
    }

    fn open_local_like(&mut self, look: &opnterm_state::Tab, cx: &mut Context<Self>) {
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string()));
        });
        if let Some(t) = tab {
            self.tabs_look(t, look, cx);
        }
    }

    /// Gives `tab` the name and color of `look`.
    pub(super) fn tabs_look(
        &mut self,
        tab: TabId,
        look: &opnterm_state::Tab,
        cx: &mut Context<Self>,
    ) {
        self.update(cx, |w| {
            w.rename(tab, look.given.as_deref().unwrap_or_default());
            w.set_color(tab, look.color);
        });
    }

    /// A tab's menu.
    pub(super) fn on_tab(&mut self, id: TabId, act: opnterm_ui::TabAct, cx: &mut Context<Self>) {
        use opnterm_ui::TabAct;
        let Some(tab) = self.workbench.read(cx).tab(id).cloned() else {
            return;
        };
        match act {
            TabAct::Rename => {
                let workbench = self.workbench.clone();
                let view = cx.new(|cx| {
                    opnterm_ui::NameDialog::new(
                        "Rename tab",
                        "Rename",
                        &tab.label(),
                        move |name, cx| {
                            workbench.update(cx, |w, cx| {
                                // Left as it was: not a name of its own.
                                if w.tab(id).is_some_and(|t| t.label() != name) {
                                    w.rename(id, &name);
                                }
                                cx.notify();
                            });
                            Ok(())
                        },
                        cx,
                    )
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            TabAct::Duplicate => match self.host_tabs.get(&id).cloned() {
                Some(h) => {
                    // A session on the server is not attached to twice.
                    let how = Opening {
                        tmux: None,
                        ..like(&h, &tab)
                    };
                    self.open_host_how(h.workspace, h.host, how, cx);
                }
                None => self.update(cx, |w| {
                    w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
                }),
            },
            TabAct::Reconnect => {
                if let Some(v) = self.content.terminals.get(&id).cloned() {
                    let wait = self.forward_runs.contains_key(&id);
                    v.update(cx, |v, cx| v.restart(wait, cx));
                } else if self.host_tabs.contains_key(&id) {
                    self.start_remote(id, INITIAL_SIZE, cx);
                }
            }
        }
    }

    /// The tab row's +: the hosts opened last, a shell here, a serial
    /// port, then every other host.
    pub(super) fn pick_new_tab(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let mut hosts = self.host_entries(cx);
        let mut v = Vec::new();
        for id in AppSettings::get(cx).recent_hosts {
            if let Some(i) = hosts
                .iter()
                .position(|e| matches!(e.target, T::Host(_, h) if h == id))
            {
                let mut e = hosts.remove(i);
                e.kind = Kind::Recent;
                v.push(e);
            }
        }
        for text in &self.recents.0 {
            if let Some(t) = opnterm_core::quick::parse_loose(text) {
                v.push(Entry {
                    kind: Kind::Recent,
                    title: text.clone(),
                    detail: "Not saved".into(),
                    target: T::Quick(t),
                });
            }
        }
        v.push(Entry {
            kind: Kind::Local,
            title: LOCAL_TAB_TITLE.to_string(),
            detail: "A shell here".into(),
            target: T::Local,
        });
        v.push(Entry {
            kind: Kind::Local,
            title: "Serial console\u{2026}".into(),
            detail: "A USB console cable".into(),
            target: T::Serial,
        });
        v.extend(hosts);
        let view = cx.new(|cx| opnterm_ui::Palette::new_tab(v, at, cx));
        self.show_picker(view, cx);
    }
}

/// Opening a host's tab as `h` was: its tmux session, its command.
fn like(h: &HostTab, tab: &opnterm_state::Tab) -> Opening {
    Opening {
        tmux: h.tmux.clone(),
        run: h.run.clone().map(|command| (command, tab.title.clone())),
        plain: h.plain,
        ..Opening::default()
    }
}
