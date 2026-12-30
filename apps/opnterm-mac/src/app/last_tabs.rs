// SPDX-License-Identifier: GPL-3.0-or-later
//! "On start, open: Where I left off" (#147): the open tabs and panes are
//! kept in a file ([`opnterm_state::open_tabs`]) and brought back at the
//! next start. A host's tab comes back not connected, with Connect and
//! Connect all, and only once its workspace is unlocked. The shared
//! keyboard always starts off.

use opnterm_core::tabs::SavedLayout;
use opnterm_state::open_tabs::{self, HostDetails, OpenKind, OpenTab, OpenTabs};

use super::*;

/// How long after a change the file is written.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(700);

#[derive(Default)]
pub(super) struct LastTabs {
    /// What the last run had open, until all of it is back.
    from_last: Option<FromLast>,
    /// Tabs brought back that were not connected yet.
    waiting: HashSet<TabId>,
    /// Each host tab's details as sealed last: sealing them again would
    /// give another text, and a locked workspace can't seal.
    sealed: HashMap<TabId, (HostDetails, opnterm_proto::B64)>,
    written: Option<OpenTabs>,
    save: Option<Task<()>>,
}

struct FromLast {
    saved: OpenTabs,
    /// The tab each one is now.
    ids: Vec<Option<TabId>>,
    /// Which were dealt with: brought back, or gone.
    done: Vec<bool>,
    /// The panes as they were left, to see whether the user has arranged
    /// them since.
    left: Option<SavedLayout>,
}

impl LastTabs {
    pub(super) fn at_start(start: StartScreen) -> LastTabs {
        let saved = (start == StartScreen::LastTabs)
            .then(|| open_tabs::load(&open_tabs::file()?))
            .flatten();
        LastTabs {
            from_last: saved.map(|saved| FromLast {
                ids: vec![None; saved.tabs.len()],
                done: vec![false; saved.tabs.len()],
                left: None,
                saved,
            }),
            ..LastTabs::default()
        }
    }
}

impl Shell {
    /// Brings back the tabs whose workspace is unlocked now.
    pub(super) fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.last_tabs.from_last else {
            return;
        };
        let ready = |w: WorkspaceId| self.data.read(cx).is_unlocked(w);
        let hosts = f.saved.tabs.iter().any(|t| t.workspace().is_some());
        if hosts && !self.data.read(cx).any_unlocked() {
            return;
        }
        let known: HashSet<WorkspaceId> = self
            .data
            .read(cx)
            .workspaces()
            .iter()
            .map(|w| w.id)
            .collect();
        let now: Vec<usize> = (0..f.done.len())
            .filter(|i| !f.done[*i])
            .filter(|i| {
                f.saved.tabs[*i]
                    .workspace()
                    .is_none_or(|w| ready(w) || !known.contains(&w))
            })
            .collect();
        if now.is_empty() {
            return;
        }
        let Some(mut f) = self.last_tabs.from_last.take() else {
            return;
        };
        let first = f.left.is_none();
        let had_dashboard = f.saved.tabs.iter().any(|t| t.kind == OpenKind::Dashboard);
        // Only the Dashboard of the start is open: it is not a tab the user
        // opened.
        let start_dashboard: Vec<TabId> = {
            let wb = self.workbench.read(cx);
            match wb.tabs().collect::<Vec<_>>().as_slice() {
                [t] if t.kind == TabKind::Dashboard => vec![t.id],
                _ => Vec::new(),
            }
        };
        let untouched = match &f.left {
            None => true,
            Some(l) => *l == self.layout_of(&f.ids, cx),
        };
        for i in now {
            f.done[i] = true;
            f.ids[i] = self.bring_back(&f.saved.tabs[i].clone(), cx);
        }
        let back = f.ids.iter().any(Option::is_some);
        if untouched {
            let (saved, ids) = (f.saved.layout.clone(), f.ids.clone());
            self.update(cx, |w| w.restore_layout(&saved, &ids));
        }
        if first && back && !had_dashboard {
            self.update(cx, |w| {
                for t in start_dashboard {
                    w.close(t);
                }
            });
        }
        f.left = Some(self.layout_of(&f.ids, cx));
        if f.done.iter().any(|d| !d) {
            self.last_tabs.from_last = Some(f);
        }
        self.waiting_changed(cx);
        cx.notify();
    }

    fn layout_of(&self, ids: &[Option<TabId>], cx: &App) -> SavedLayout {
        // Tabs that are not there keep their number.
        let ids: Vec<TabId> = ids.iter().map(|t| t.unwrap_or(TabId(u64::MAX))).collect();
        self.workbench.read(cx).save_layout(&ids)
    }

    fn bring_back(&mut self, t: &OpenTab, cx: &mut Context<Self>) -> Option<TabId> {
        let mut tab = None;
        let (given, color) = match &t.kind {
            OpenKind::Dashboard => {
                self.update(cx, |w| tab = Some(w.open_dashboard()));
                return tab;
            }
            OpenKind::Local { given } => {
                self.update(cx, |w| {
                    tab = Some(w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string()));
                });
                (given.clone(), t.color)
            }
            OpenKind::Host {
                workspace,
                host,
                sealed,
            } => {
                let (workspace, host) = (*workspace, *host);
                // Deleted since: it stays away.
                let name = self.find_host(workspace, host, cx)?.name.clone();
                let d = sealed
                    .as_ref()
                    .and_then(|s| self.data.read(cx).open_open_tab(workspace, s))
                    .unwrap_or_default();
                let (run, title) = match d.run.clone() {
                    Some((command, title)) => (Some(command), title),
                    None => (None, name),
                };
                self.update(cx, |w| tab = Some(w.open(TabKind::Host(host), title)));
                let id = tab?;
                self.host_tabs.insert(
                    id,
                    HostTab {
                        workspace,
                        host,
                        connection: None,
                        tmux: d.tmux.clone(),
                        run,
                        plain: d.plain,
                        server: d.server,
                        server_exec: None,
                        approval: Vec::new(),
                    },
                );
                let view = TerminalView::waiting(self.prefs.scrollback, self.prefs.clone(), cx);
                view.update(cx, |v, cx| v.set_waiting(false, cx));
                self.add_view(id, view, cx);
                self.set_status(
                    id,
                    TabStatus::Disconnected(opnterm_ui::terminal_view::NOT_CONNECTED.into()),
                    cx,
                );
                self.last_tabs.waiting.insert(id);
                (d.given, t.color)
            }
        };
        let id = tab?;
        self.update(cx, |w| {
            w.rename(id, given.as_deref().unwrap_or_default());
            w.set_color(id, color);
        });
        Some(id)
    }

    /// "Connect all" shows while more than one tab waits.
    fn waiting_changed(&mut self, cx: &mut Context<Self>) {
        let others = self.last_tabs.waiting.len() > 1;
        for t in &self.last_tabs.waiting {
            if let Some(v) = self.content.terminals.get(t).cloned() {
                v.update(cx, |v, cx| v.set_waiting(others, cx));
            }
        }
    }

    /// Connect on a tab that was brought back, or Connect all.
    pub(super) fn connect_waiting(&mut self, tab: TabId, all: bool, cx: &mut Context<Self>) {
        let mut tabs: Vec<TabId> = match all {
            true => self.last_tabs.waiting.iter().copied().collect(),
            false => vec![tab],
        };
        tabs.sort_by_key(|t| t.0);
        for t in tabs {
            self.connect_first(t, cx);
        }
    }

    /// The first connection of a tab that was brought back: held by an
    /// approval rule like opening it, and offered a session that still runs
    /// on the server.
    fn connect_first(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(h) = self.host_tabs.get(&tab).cloned() else {
            return;
        };
        let title = match &h.run {
            Some(command) => format!("Run {command}"),
            None => "Open a terminal".to_string(),
        };
        let mut item = opnterm_ui::approvals::Item::new(
            h.workspace,
            h.host,
            opnterm_proto::approvals::ActionKind::Terminal,
            &title,
        );
        if let Some(command) = &h.run {
            item = item.text(command);
        }
        let this = cx.weak_entity();
        let data = self.data.clone();
        let items = if h.server.is_some() {
            Vec::new()
        } else {
            vec![item]
        };
        opnterm_ui::approvals::guard(&data, items, cx, move |ids, cx| {
            let ids = ids.to_vec();
            let _ = this.update(cx, |shell, cx| {
                // Pressed twice, or closed meanwhile.
                if !shell.last_tabs.waiting.remove(&tab)
                    || shell.workbench.read(cx).tab(tab).is_none()
                {
                    return;
                }
                shell.waiting_changed(cx);
                if let Some(ht) = shell.host_tabs.get_mut(&tab) {
                    ht.approval = ids;
                }
                let fresh = h.server.is_none() && h.tmux.is_none() && h.run.is_none() && !h.plain;
                let size = shell
                    .content
                    .terminals
                    .get(&tab)
                    .map_or(INITIAL_SIZE, |v| v.read(cx).size());
                let name = shell
                    .workbench
                    .read(cx)
                    .tab(tab)
                    .map_or_else(String::new, |t| t.title.clone());
                if fresh {
                    shell.offer_detached(tab, h.workspace, h.host, name, cx);
                } else {
                    shell.start_remote(tab, size, cx);
                }
            });
            // Reported once the tab connects.
            false
        });
    }

    /// Writes the open tabs a moment after a change.
    pub(super) fn save_tabs_soon(&mut self, cx: &mut Context<Self>) {
        if self.last_tabs.save.is_some() {
            return;
        }
        self.last_tabs.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |shell, cx| {
                shell.last_tabs.save = None;
                shell.save_tabs(cx);
            });
        }));
    }

    /// Writes the open tabs now, if they changed. With another choice for
    /// "On start, open" nothing is kept.
    pub(super) fn save_tabs(&mut self, cx: &mut Context<Self>) {
        let Some(path) = open_tabs::file() else {
            return;
        };
        if AppSettings::get(cx).start_screen != StartScreen::LastTabs {
            self.last_tabs.written = None;
            self.last_tabs.sealed.clear();
            if path.exists() {
                let _ = std::fs::remove_file(path);
            }
            return;
        }
        // None of the last run's tabs is back yet: they stay the ones kept.
        if (self.last_tabs.from_last.as_ref()).is_some_and(|f| f.left.is_none()) {
            return;
        }
        let now = self.open_tabs(cx);
        if self.last_tabs.written.as_ref() == Some(&now) {
            return;
        }
        if let Err(e) = open_tabs::save(&path, &now) {
            eprintln!("opnterm: could not save the open tabs: {e}");
            return;
        }
        self.last_tabs.written = Some(now);
    }

    fn open_tabs(&mut self, cx: &mut Context<Self>) -> OpenTabs {
        let mut ids = Vec::new();
        let mut tabs = Vec::new();
        let wb = self.workbench.read(cx);
        // A page over the split is not one of its panes' tabs.
        let over = wb.pane_count() > 1 && wb.page_is_full();
        let entries: Vec<_> = wb
            .pane_ids()
            .into_iter()
            .flat_map(|p| {
                let active = wb.pane(p).and_then(|(_, a)| a);
                wb.entries(p).into_iter().map(move |e| (e, active))
            })
            .filter_map(|(e, active)| Some((wb.tab(e.lead)?.clone(), e, active)))
            .collect();
        for (tab, e, active) in entries {
            let kind = match tab.kind {
                TabKind::Dashboard if !over => OpenKind::Dashboard,
                TabKind::Local => OpenKind::Local {
                    given: tab.given.clone(),
                },
                TabKind::Editor(_) => continue,
                // Its tools come back as the host's terminal.
                k => {
                    let Some((workspace, host)) = k.host().and_then(|h| {
                        let ws = match self.host_tabs.get(&tab.id) {
                            Some(t) => t.workspace,
                            None => self.workspace_of_host(h, cx)?,
                        };
                        Some((ws, h))
                    }) else {
                        continue;
                    };
                    if self.quick_hosts.contains_key(&host) {
                        continue;
                    }
                    OpenKind::Host {
                        workspace,
                        host,
                        sealed: self.sealed_details(&tab, workspace, cx),
                    }
                }
            };
            // The one in front, for the pane's place.
            ids.push(active.filter(|a| e.members.contains(a)).unwrap_or(e.lead));
            tabs.push(OpenTab {
                kind,
                color: tab.color,
            });
        }
        let layout = self.workbench.read(cx).save_layout(&ids);
        let mut all = OpenTabs { tabs, layout };
        if let Some(f) = &self.last_tabs.from_last {
            for (t, _) in f.saved.tabs.iter().zip(&f.done).filter(|(_, d)| !**d) {
                all.keep(t.clone());
            }
        }
        let open: HashSet<TabId> = self.workbench.read(cx).tabs().map(|t| t.id).collect();
        self.last_tabs.sealed.retain(|t, _| open.contains(t));
        self.last_tabs.waiting.retain(|t| open.contains(t));
        all
    }

    fn sealed_details(
        &mut self,
        tab: &opnterm_state::Tab,
        ws: WorkspaceId,
        cx: &App,
    ) -> Option<opnterm_proto::B64> {
        let h = self.host_tabs.get(&tab.id);
        let d = HostDetails {
            given: tab.given.clone(),
            tmux: h.and_then(|h| h.tmux.clone()),
            run: h.and_then(|h| Some((h.run.clone()?, tab.title.clone()))),
            plain: h.is_some_and(|h| h.plain),
            server: h.and_then(|h| h.server),
        };
        let kept = self.last_tabs.sealed.get(&tab.id);
        if let Some((_, s)) = kept.filter(|k| k.0 == d) {
            return Some(s.clone());
        }
        match self.data.read(cx).seal_open_tab(ws, &d) {
            Some(s) => {
                self.last_tabs.sealed.insert(tab.id, (d, s.clone()));
                Some(s)
            }
            // Locked: as it was before.
            None => kept.map(|k| k.1.clone()),
        }
    }
}
