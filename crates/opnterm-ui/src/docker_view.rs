// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tab of an SSH host (#106): its containers grouped by Compose
//! project, filtered and searched, with state, uptime, ports and use;
//! container actions (Remove asks) and project actions (Down asks); a
//! container's logs (follow, last N, search, timestamps, download), live
//! stats, inspect (environment values hidden until clicked) and Shell; and
//! images, volumes and networks with what uses them, and prune. Commands
//! run over the host's SSH connection through [`RemoteTmux`], built and read
//! by `opnterm_core::docker`; as the user, or through sudo with the host's
//! sudo password when the user may not use Docker.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::*, px,
};
use opnterm_core::docker::{
    Access, Container, ContainerAction, ContainerFilter, DEFAULT_LOG_LINES, Inspect, LogLine,
    NO_DOCKER_STATUS, NO_DOCKER_TEXT, NO_PERMISSION_TEXT, Project, ProjectAction, ResourceKind,
    Resources, Stats, action_command, add_logs, denied, error_text as docker_error, grouped,
    inspect_command, last_time, list_command, logs_command, logs_file_name, parse_containers,
    parse_inspect, parse_logs, parse_resources, parse_stats, project_command, prune_command,
    prune_done, resources_command, shell_command, shown_logs, stats_command,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::run_history::{Again, RunEntry, RunKind};
use opnterm_state::AppData;

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::tmux_view::RemoteTmux;
use crate::widgets::{ButtonKind, button, caption, disabled, error_text, segment, segments};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerEvent {
    /// Sign in again after a failure.
    Reconnect,
    /// Open a terminal tab running `command`, titled `title`.
    Shell { command: String, title: String },
}

const LIST_EVERY: Duration = Duration::from_secs(10);
const LIVE_EVERY: Duration = Duration::from_secs(2);
const KEEP_LINES: usize = 10_000;
const LINE_CHOICES: [u32; 4] = [100, 200, 500, 1000];

enum State {
    Connecting,
    Failed(String),
    NoDocker,
    Denied,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Containers,
    Resources(ResourceKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Logs,
    Stats,
    Inspect,
}

type Done = Box<
    dyn FnOnce(&mut DockerView, Result<(String, Option<u32>), String>, &mut Context<DockerView>),
>;

pub struct DockerView {
    host_name: String,
    data: Entity<AppData>,
    workspace: WorkspaceId,
    host: HostId,
    modals: Entity<ModalLayer>,
    remote: Option<Rc<dyn RemoteTmux>>,
    state: State,
    /// Docker runs through sudo (the user may not use it).
    sudo: bool,
    section: Section,
    containers: Vec<Container>,
    resources: Option<Resources>,
    filter: ContainerFilter,
    search: Entity<TextField>,
    selected: Option<String>,
    pane: Pane,
    logs: Vec<LogLine>,
    lines: u32,
    follow: bool,
    timestamps: bool,
    log_search: Entity<TextField>,
    stats: Option<Stats>,
    inspect: Option<Inspect>,
    revealed: HashSet<String>,
    note: Option<(String, bool)>,
    listing: bool,
    busy: bool,
    live_busy: bool,
    /// Run again (#108): done once the containers are listed.
    pending: Option<Again>,
    _poll: Task<()>,
    _live: Task<()>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<DockerEvent> for DockerView {}

impl DockerView {
    pub fn new(
        host_name: String,
        data: Entity<AppData>,
        workspace: WorkspaceId,
        host: HostId,
        modals: Entity<ModalLayer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIST_EVERY).await;
                if this.update(cx, |v, cx| v.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let live = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_EVERY).await;
                if this.update(cx, |v, cx| v.live_tick(cx)).is_err() {
                    break;
                }
            }
        });
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search containers"));
        let log_search = cx.new(|cx| TextField::new("", cx).placeholder("Search the log"));
        let redraw = |_: &mut Self, _, e: &TextFieldEvent, cx: &mut Context<Self>| {
            if matches!(e, TextFieldEvent::Changed) {
                cx.notify()
            }
        };
        let subs = vec![
            cx.subscribe(&search, redraw),
            cx.subscribe(&log_search, redraw),
        ];
        DockerView {
            host_name,
            data,
            workspace,
            host,
            modals,
            remote: None,
            state: State::Connecting,
            sudo: false,
            section: Section::Containers,
            containers: Vec::new(),
            resources: None,
            filter: ContainerFilter::All,
            search,
            selected: None,
            pane: Pane::Logs,
            logs: Vec::new(),
            lines: DEFAULT_LOG_LINES,
            follow: false,
            timestamps: false,
            log_search,
            stats: None,
            inspect: None,
            revealed: HashSet::new(),
            note: None,
            listing: false,
            busy: false,
            live_busy: false,
            pending: None,
            _poll: poll,
            _live: live,
            _subs: subs,
        }
    }

    pub fn connected(&mut self, remote: Rc<dyn RemoteTmux>, cx: &mut Context<Self>) {
        self.remote = Some(remote);
        self.state = State::Ready;
        self.refresh(cx);
        cx.notify();
    }

    pub fn failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.remote = None;
        self.state = State::Failed(reason);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.remote.take() {
            r.close(cx);
        }
    }

    fn password(&self, cx: &gpui::App) -> Option<String> {
        self.data
            .read(cx)
            .snapshot(self.workspace)
            .and_then(|s| {
                let h = s.hosts.iter().find(|h| h.id == self.host)?;
                opnterm_core::inherit::sudo_password_in(h, &s.folders)
            })
            .map(|p| p.expose().to_string())
    }

    fn access(&self, cx: &gpui::App) -> Access {
        match self.password(cx).filter(|_| self.sudo) {
            Some(p) => Access::sudo(&p),
            None => Access::user(),
        }
    }

    /// Runs the command `make` builds for the current access; when the user
    /// may not use Docker and a sudo password is saved, switches to sudo
    /// and runs it again.
    fn run(
        &self,
        make: impl Fn(&Access) -> Option<String> + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(String, Option<u32>), String>, &mut Context<Self>)
        + 'static,
    ) {
        let Some(command) = make(&self.access(cx)) else {
            return;
        };
        self.run_once(
            command,
            cx,
            Box::new(move |v, r, cx| {
                let switch = matches!(&r, Ok((out, s)) if *s != Some(0) && denied(out))
                    && !v.sudo
                    && v.password(cx).is_some();
                if !switch {
                    return then(v, r, cx);
                }
                v.sudo = true;
                match make(&v.access(cx)) {
                    Some(c) => v.run_once(c, cx, Box::new(then)),
                    None => then(v, r, cx),
                }
            }),
        );
    }

    fn run_once(&self, command: String, cx: &mut Context<Self>, then: Done) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let this = cx.weak_entity();
        remote.run(
            command,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| then(v, r, cx));
            }),
        );
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.listing || self.remote.is_none() || matches!(self.state, State::Failed(_)) {
            return;
        }
        self.listing = true;
        self.run(
            |a| Some(list_command(a)),
            cx,
            |v, r, cx| {
                v.listing = false;
                match r {
                    Ok((_, Some(NO_DOCKER_STATUS))) => v.state = State::NoDocker,
                    Ok((out, _)) if denied(&out) && parse_containers(&out).is_empty() => {
                        v.state = State::Denied
                    }
                    Ok((out, _)) => {
                        v.state = State::Ready;
                        v.containers = parse_containers(&out);
                        if v.selected.is_none()
                            && let Some(c) = v.containers.first().map(|c| c.name.clone())
                        {
                            v.select(c, cx);
                        }
                        if let Section::Resources(_) = v.section {
                            v.load_resources(cx);
                        }
                        if let Some(again) = v.pending.take() {
                            v.do_again(again, cx);
                        }
                    }
                    Err(e) => {
                        v.remote = None;
                        v.state = State::Failed(e);
                    }
                }
                cx.notify();
            },
        );
    }

    /// Run again from the run history (#108), already confirmed: done as
    /// soon as the containers are listed (now, if they are).
    pub fn queue_again(&mut self, again: Again, cx: &mut Context<Self>) {
        let ready = matches!(self.state, State::Ready) && !self.listing && self.remote.is_some();
        if ready {
            self.do_again(again, cx);
        } else {
            self.pending = Some(again);
        }
        cx.notify();
    }

    fn do_again(&mut self, again: Again, cx: &mut Context<Self>) {
        match again {
            Again::Container { name, action } => {
                let Some(c) = self.containers.iter().find(|c| c.name == name).cloned() else {
                    self.note = Some((format!("No container named {name} on this host."), true));
                    return;
                };
                self.section = Section::Containers;
                self.select(c.name.clone(), cx);
                let (id, c2) = (c.id.clone(), c.clone());
                self.change(
                    move |a| action_command(action, &id, a),
                    format!("{}\u{2026}", action.label()),
                    move |_| action.done_text(&c2),
                    (
                        format!("{} {}", action.label(), c.name),
                        Again::Container { name, action },
                    ),
                    cx,
                );
            }
            Again::Project { name, action } => {
                let p = self
                    .containers
                    .iter()
                    .filter_map(|c| c.project.clone())
                    .find(|p| p.name == name)
                    .unwrap_or(Project {
                        name: name.clone(),
                        dir: None,
                        files: Vec::new(),
                    });
                let (p1, p2) = (p.clone(), p.clone());
                self.change(
                    move |a| project_command(action, &p1, a),
                    format!("{} {}\u{2026}", action.label(), p.name),
                    move |_| action.done_text(&p2),
                    (
                        format!("{} {}", action.label(), p.name),
                        Again::Project { name, action },
                    ),
                    cx,
                );
            }
            Again::Prune { kind } => {
                self.change(
                    move |a| Some(prune_command(kind, a)),
                    "Removing\u{2026}".into(),
                    move |out| prune_done(kind, out),
                    (
                        format!("Remove unused {}", kind.label().to_lowercase()),
                        Again::Prune { kind },
                    ),
                    cx,
                );
            }
            _ => {}
        }
    }

    fn selected(&self) -> Option<&Container> {
        let n = self.selected.as_ref()?;
        self.containers.iter().find(|c| &c.name == n)
    }

    fn select(&mut self, name: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&name) {
            return;
        }
        self.selected = Some(name);
        self.logs.clear();
        self.follow = false;
        self.stats = None;
        self.inspect = None;
        self.revealed.clear();
        self.note = None;
        self.load_pane(cx);
        cx.notify();
    }

    fn set_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.pane = pane;
        self.load_pane(cx);
        cx.notify();
    }

    fn load_pane(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.selected.clone() else {
            return;
        };
        match self.pane {
            Pane::Logs => self.load_logs(cx),
            Pane::Stats => self.load_stats(cx),
            Pane::Inspect => {
                let n = name.clone();
                self.run(
                    move |a| inspect_command(&n, a),
                    cx,
                    move |v, r, cx| {
                        if v.selected.as_ref() == Some(&name)
                            && let Ok((out, _)) = r
                        {
                            v.inspect = parse_inspect(&out);
                            if v.inspect.is_none() {
                                v.note = Some((docker_error(&out, Some(1)), true));
                            }
                            cx.notify();
                        }
                    },
                );
            }
        }
    }

    fn load_logs(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.selected.clone() else {
            return;
        };
        let (n, lines) = (name.clone(), self.lines);
        self.run(
            move |a| logs_command(&n, lines, None, a),
            cx,
            move |v, r, cx| {
                if v.selected.as_ref() != Some(&name) {
                    return;
                }
                match r {
                    Ok((out, Some(0) | None)) => v.logs = parse_logs(&out),
                    Ok((out, status)) => v.note = Some((docker_error(&out, status), true)),
                    Err(e) => v.note = Some((e, true)),
                }
                cx.notify();
            },
        );
    }

    fn load_stats(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.selected.clone() else {
            return;
        };
        self.live_busy = true;
        let n = name.clone();
        self.run(
            move |a| stats_command(&n, a),
            cx,
            move |v, r, cx| {
                v.live_busy = false;
                if v.selected.as_ref() == Some(&name)
                    && let Ok((out, _)) = r
                {
                    v.stats = parse_stats(&out);
                    cx.notify();
                }
            },
        );
    }

    /// Every 2 seconds: new log lines while following, or the stats.
    fn live_tick(&mut self, cx: &mut Context<Self>) {
        if self.live_busy || self.busy || self.section != Section::Containers {
            return;
        }
        let Some(name) = self.selected.clone() else {
            return;
        };
        match self.pane {
            Pane::Stats => self.load_stats(cx),
            Pane::Logs if self.follow => {
                let since = last_time(&self.logs).map(str::to_string);
                let lines = self.lines;
                self.live_busy = true;
                let n = name.clone();
                self.run(
                    move |a| logs_command(&n, lines, since.as_deref(), a),
                    cx,
                    move |v, r, cx| {
                        v.live_busy = false;
                        if v.selected.as_ref() == Some(&name)
                            && let Ok((out, Some(0) | None)) = r
                        {
                            let before = v.logs.len();
                            add_logs(&mut v.logs, parse_logs(&out), KEEP_LINES);
                            if v.logs.len() != before {
                                cx.notify();
                            }
                        }
                    },
                );
            }
            _ => {}
        }
    }

    fn load_resources(&mut self, cx: &mut Context<Self>) {
        self.run(
            |a| Some(resources_command(a)),
            cx,
            |v, r, cx| {
                match r {
                    Ok((out, _)) => v.resources = Some(parse_resources(&out, &v.containers)),
                    Err(e) => v.note = Some((e, true)),
                }
                cx.notify();
            },
        );
    }

    fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.note = None;
        if matches!(section, Section::Resources(_)) && self.resources.is_none() {
            self.load_resources(cx);
        }
        cx.notify();
    }

    fn confirm_then(
        &mut self,
        question: Option<(String, String)>,
        label: &'static str,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        match question {
            None => go(self, cx),
            Some((title, body)) => {
                let this = cx.weak_entity();
                let go = Rc::new(go);
                let view = cx.new(|cx| {
                    ConfirmDialog::new(
                        title,
                        body,
                        label,
                        move |cx| {
                            let go = go.clone();
                            this.update(cx, |v, cx| go(v, cx))
                                .map_err(|_| "The tab is closed.".to_string())
                        },
                        cx,
                    )
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
        }
    }

    /// Runs a command that changes something, says how it went, lists again.
    /// `title` and `again` are what the run history keeps (#108).
    /// An approval rule may hold it (#110): then it runs once approved.
    fn change(
        &mut self,
        make: impl Fn(&Access) -> Option<String> + 'static,
        working: String,
        done: impl FnOnce(&str) -> String + 'static,
        (title, again): (String, Again),
        cx: &mut Context<Self>,
    ) {
        let item = crate::approvals::Item::new(
            self.workspace,
            self.host,
            opnterm_proto::approvals::ActionKind::Docker,
            &title,
        )
        .again(again.clone());
        let this = cx.weak_entity();
        crate::approvals::guard(&self.data.clone(), vec![item], cx, move |_, cx| {
            this.update(cx, |v, cx| {
                v.change_now(make, working, done, (title, again), cx)
            })
            .is_ok()
        });
    }

    fn change_now(
        &mut self,
        make: impl Fn(&Access) -> Option<String> + 'static,
        working: String,
        done: impl FnOnce(&str) -> String + 'static,
        (title, again): (String, Again),
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.note = Some((working, false));
        cx.notify();
        let mut entry = RunEntry::action(
            RunKind::Docker,
            &title,
            self.workspace,
            self.host,
            &self.host_name,
            &crate::run_books::device_name(),
            Some(again),
            opnterm_state::now_ms(),
        );
        self.run(make, cx, move |v, r, cx| {
            entry.action_result(&r, opnterm_state::now_ms());
            crate::run_books::log(entry, cx);
            v.busy = false;
            v.note = Some(match r {
                Ok((out, Some(0) | None)) => (done(&out), false),
                Ok((out, status)) => (docker_error(&out, status), true),
                Err(e) => (e, true),
            });
            v.resources = None;
            v.refresh(cx);
            if let Section::Resources(_) = v.section {
                v.load_resources(cx);
            }
            cx.notify();
        });
    }

    fn container_action(&mut self, action: ContainerAction, cx: &mut Context<Self>) {
        let Some(c) = self.selected().cloned() else {
            return;
        };
        self.confirm_then(action.confirm(&c), action.label(), cx, move |v, cx| {
            let (id, c2) = (c.id.clone(), c.clone());
            v.change(
                move |a| action_command(action, &id, a),
                format!("{}\u{2026}", action.label()),
                move |_| action.done_text(&c2),
                (
                    format!("{} {}", action.label(), c.name),
                    Again::Container {
                        name: c.name.clone(),
                        action,
                    },
                ),
                cx,
            );
        });
    }

    fn project_action(&mut self, action: ProjectAction, p: Project, cx: &mut Context<Self>) {
        self.confirm_then(action.confirm(&p), action.label(), cx, move |v, cx| {
            let (p1, p2) = (p.clone(), p.clone());
            v.change(
                move |a| project_command(action, &p1, a),
                format!("{} {}\u{2026}", action.label(), p.name),
                move |_| action.done_text(&p2),
                (
                    format!("{} {}", action.label(), p.name),
                    Again::Project {
                        name: p.name.clone(),
                        action,
                    },
                ),
                cx,
            );
        });
    }

    fn prune(&mut self, kind: ResourceKind, cx: &mut Context<Self>) {
        self.confirm_then(Some(kind.prune_question()), "Remove", cx, move |v, cx| {
            v.change(
                move |a| Some(prune_command(kind, a)),
                "Removing\u{2026}".into(),
                move |out| prune_done(kind, out),
                (
                    format!("Remove unused {}", kind.label().to_lowercase()),
                    Again::Prune { kind },
                ),
                cx,
            );
        });
    }

    fn shell(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.selected() else { return };
        if let Some(command) = shell_command(&c.name, self.sudo) {
            let title = format!("{}: {}", self.host_name, c.name);
            cx.emit(DockerEvent::Shell { command, title });
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.selected() else { return };
        let text = shown_logs(&self.logs, "", self.timestamps).join("\n") + "\n";
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some(&logs_file_name(&c.name)));
        cx.spawn(async move |this, cx| {
            let note = match rx.await {
                Ok(Ok(Some(path))) => match std::fs::write(&path, text) {
                    Ok(()) => Some((format!("Saved the log to {}.", path.display()), false)),
                    Err(e) => Some((format!("Could not save the log: {e}"), true)),
                },
                _ => None,
            };
            let _ = this.update(cx, |v, cx| {
                if note.is_some() {
                    v.note = note;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ----- rendering -----

    fn tone_color(tone: &str, theme: &Theme) -> gpui::Hsla {
        match tone {
            "ok" => theme.success,
            "err" => theme.danger,
            "warn" => theme.warning,
            _ => theme.text_muted,
        }
    }

    fn container_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let q = self.search.read(cx).text().to_string();
        let groups = grouped(&self.containers, self.filter, &q);
        let mut list = div()
            .id("docker-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p(px(8.0))
            .overflow_y_scroll();
        let mut i = 0usize;
        for (gi, (project, cs)) in groups.iter().enumerate() {
            let head = match project {
                Some(p) => {
                    let mut row = div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .pt(px(8.0))
                        .pb(px(2.0))
                        .px(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(80.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(p.name.clone()),
                        );
                    for (ai, a) in ProjectAction::ALL.into_iter().enumerate() {
                        let p = (*p).clone();
                        let b = button(
                            ("docker-proj", gi * 10 + ai),
                            a.label(),
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(22.0))
                        .text_size(px(11.0));
                        row = row.child(if self.busy {
                            disabled(b)
                        } else {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.project_action(a, p.clone(), cx)
                            }))
                        });
                    }
                    row
                }
                None if groups.len() > 1 => div()
                    .pt(px(8.0))
                    .px(px(6.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Not in a project"),
                None => div(),
            };
            list = list.child(head);
            for c in cs {
                let on = self.selected.as_ref() == Some(&c.name);
                let name = c.name.clone();
                let use_text = match (&c.cpu, &c.memory) {
                    (Some(cpu), Some(mem)) => format!(" \u{b7} {cpu} \u{b7} {mem}"),
                    _ => String::new(),
                };
                list = list.child(
                    div()
                        .id(("docker-row", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .when(on, |d| d.bg(theme.accent_soft).text_color(theme.text))
                        .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                        .child(crate::chrome::status_dot(
                            Self::tone_color(c.state.tone(), theme),
                            8.0,
                            theme,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .when(c.state.problem(), |d| d.text_color(theme.danger))
                                        .child(c.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(format!(
                                            "{} \u{b7} {}{use_text}",
                                            c.state.label(),
                                            c.uptime()
                                        )),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.select(name.clone(), cx))),
                );
                i += 1;
            }
        }
        if i == 0 {
            list = list.child(div().p(px(8.0)).child(caption(
                if self.containers.is_empty() {
                    "No containers on this host."
                } else {
                    "No container matches."
                },
                theme,
            )));
        }
        list
    }

    fn mono_box(
        &self,
        id: &'static str,
        lines: Vec<String>,
        empty: &str,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let mut body = div()
            .id(id)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0))
            .overflow_y_scroll();
        if lines.is_empty() {
            body = body.child(caption(empty.to_string(), theme));
        }
        for l in lines {
            body = body.child(div().whitespace_nowrap().child(l));
        }
        body
    }

    fn rows(rows: Vec<(String, String)>, theme: &Theme) -> gpui::Div {
        let mut d = div().flex().flex_col().gap(px(6.0));
        for (k, v) in rows {
            d = d.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child(k),
                    )
                    .child(div().flex_1().min_w_0().child(v)),
            );
        }
        d
    }

    fn logs_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let q = self.log_search.read(cx).text().to_string();
        let mut counts = segments(theme);
        for (i, n) in LINE_CHOICES.into_iter().enumerate() {
            counts = counts.child(
                segment(
                    ("docker-lines", i),
                    n.to_string(),
                    self.lines == n,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lines = n;
                    this.load_logs(cx);
                })),
            );
        }
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            button(
                id,
                label,
                if on {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
                theme,
            )
            .h(px(28.0))
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(counts)
                    .child(
                        toggle("docker-follow", "Follow live", self.follow).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.follow = !this.follow;
                                cx.notify();
                            },
                        )),
                    )
                    .child(toggle("docker-ts", "Timestamps", self.timestamps).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.timestamps = !this.timestamps;
                            cx.notify();
                        }),
                    ))
                    .child(
                        button(
                            "docker-logs-refresh",
                            "Refresh",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| this.load_logs(cx))),
                    )
                    .child(
                        button("docker-download", "Download", ButtonKind::Secondary, theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
                    ),
            )
            .child(self.log_search.clone())
            .child(self.mono_box(
                "docker-logs",
                shown_logs(&self.logs, &q, self.timestamps),
                "No log lines.",
                theme,
            ))
    }

    fn inspect_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut d = div()
            .id("docker-inspect")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(10.0))
            .overflow_y_scroll();
        let Some(i) = &self.inspect else {
            return d.child(caption("Reading the container\u{2026}", theme));
        };
        d = d.child(Self::rows(
            vec![
                ("Image".into(), i.image.clone()),
                ("Command".into(), i.command.clone()),
                ("Created".into(), i.created.clone()),
                ("Started".into(), i.started.clone()),
                ("Restart policy".into(), i.restart_policy.clone()),
                ("Restarts".into(), i.restarts.to_string()),
            ],
            theme,
        ));
        let section = |t: &str| crate::chrome::section_header(t, theme);
        d = d.child(section("Environment"));
        let mut env = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0));
        for (n, (k, v)) in i.env.iter().enumerate() {
            let shown = self.revealed.contains(k);
            let key = k.clone();
            env = env.child(
                div()
                    .id(("docker-env", n))
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .child(format!("{k}="))
                    .child(
                        div()
                            .text_color(if shown { theme.text } else { theme.text_muted })
                            .child(if shown {
                                v.clone()
                            } else {
                                "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022} (click to show)"
                                    .into()
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.revealed.remove(&key) {
                            this.revealed.insert(key.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        d = d.child(env);
        for (title, items) in [("Mounts", &i.mounts), ("Networks", &i.networks)] {
            d = d.child(section(title));
            d = d.child(if items.is_empty() {
                caption("None.", theme)
            } else {
                let mut l = div().flex().flex_col().gap(px(2.0));
                for m in items {
                    l = l.child(div().child(m.clone()));
                }
                l
            });
        }
        d = d.child(section("Labels"));
        d.child(Self::rows(i.labels.clone(), theme))
    }

    fn container_detail(&self, c: &Container, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut actions = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, a) in ContainerAction::ALL.into_iter().enumerate() {
            let b = button(("docker-act", i), a.label(), ButtonKind::Secondary, theme).h(px(28.0));
            actions = actions.child(if a.fits(c) && !self.busy {
                b.on_click(cx.listener(move |this, _, _, cx| this.container_action(a, cx)))
            } else {
                disabled(b)
            });
        }
        let shell = button("docker-shell", "Shell", ButtonKind::Primary, theme).h(px(28.0));
        actions = actions.child(
            if c.state.up() && c.state != opnterm_core::docker::ContainerState::Paused {
                shell.on_click(cx.listener(|this, _, _, cx| this.shell(cx)))
            } else {
                disabled(shell)
            },
        );
        let mut panes = segments(theme);
        for (i, (p, label)) in [
            (Pane::Logs, "Logs"),
            (Pane::Stats, "Stats"),
            (Pane::Inspect, "Inspect"),
        ]
        .into_iter()
        .enumerate()
        {
            panes = panes.child(
                segment(("docker-pane", i), label, self.pane == p, true, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_pane(p, cx))),
            );
        }
        let mut facts = vec![
            ("Image".to_string(), c.image.clone()),
            ("Status".to_string(), c.status.clone()),
        ];
        if !c.ports.is_empty() {
            facts.push(("Ports".into(), c.ports.clone()));
        }
        if let (Some(p), Some(s)) = (&c.project, &c.service) {
            facts.push(("Compose".into(), format!("{} \u{b7} {s}", p.name)));
        }
        let body = match self.pane {
            Pane::Logs => self.logs_pane(theme, cx).into_any_element(),
            Pane::Stats => match &self.stats {
                Some(s) => Self::rows(
                    s.rows()
                        .into_iter()
                        .map(|(k, v)| (k.to_string(), v))
                        .collect(),
                    theme,
                )
                .into_any_element(),
                None => caption(
                    if c.state.up() {
                        "Reading the stats\u{2026}"
                    } else {
                        "It is not running."
                    },
                    theme,
                )
                .into_any_element(),
            },
            Pane::Inspect => self.inspect_pane(theme, cx).into_any_element(),
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(14.0))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(format!(
                        "{} \u{b7} {}",
                        self.host_name, c.name
                    ))),
            )
            .child(Self::rows(facts, theme).text_size(px(12.0)))
            .child(actions)
            .children(self.note_line(theme))
            .child(div().w(px(260.0)).child(panes))
            .child(div().flex().flex_col().flex_1().min_h_0().child(body))
    }

    fn note_line(&self, theme: &Theme) -> Option<gpui::Div> {
        self.note.clone().map(|(t, err)| {
            if err {
                error_text(t, theme)
            } else {
                caption(t, theme)
            }
        })
    }

    fn resources_pane(
        &self,
        kind: ResourceKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut list = div()
            .id("docker-resources")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(4.0))
            .overflow_y_scroll();
        match &self.resources {
            None => list = list.child(caption("Reading\u{2026}", theme)),
            Some(r) => {
                let items = kind.of(r);
                if items.is_empty() {
                    list = list.child(caption("None.", theme));
                }
                for (i, item) in items.iter().enumerate() {
                    let used = if item.used_by.is_empty() {
                        "unused".to_string()
                    } else {
                        format!("used by {}", item.used_by.join(", "))
                    };
                    let detail = [item.size.as_str(), item.detail.as_str(), used.as_str()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" \u{b7} ");
                    list = list.child(
                        div()
                            .id(("docker-res", i))
                            .flex()
                            .flex_col()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_input)
                            .child(div().child(item.name.clone()))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if item.used_by.is_empty() {
                                        theme.warning
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(detail),
                            ),
                    );
                }
            }
        }
        let prune =
            button("docker-prune", "Prune unused", ButtonKind::Secondary, theme).h(px(28.0));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(format!(
                                "{} on {}",
                                kind.label(),
                                self.host_name
                            ))),
                    )
                    .child(if self.busy {
                        disabled(prune)
                    } else {
                        prune.on_click(cx.listener(move |this, _, _, cx| this.prune(kind, cx)))
                    }),
            )
            .children(self.note_line(theme))
            .child(list)
    }
}

impl Render for DockerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let message = match &self.state {
            State::Connecting => Some((format!("Connecting to {}\u{2026}", self.host_name), false)),
            State::Failed(e) => Some((e.clone(), true)),
            State::NoDocker => Some((NO_DOCKER_TEXT.to_string(), false)),
            State::Denied => Some((NO_PERMISSION_TEXT.to_string(), false)),
            State::Ready => None,
        };
        if let Some((text, failed)) = message {
            let mut d = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .p(px(24.0))
                .bg(theme.bg)
                .text_color(theme.text_muted)
                .child(text);
            if failed || matches!(self.state, State::Denied) {
                d = d.child(
                    button(
                        "docker-reconnect",
                        if failed { "Reconnect" } else { "Try again" },
                        ButtonKind::Primary,
                        &theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if failed {
                            cx.emit(DockerEvent::Reconnect)
                        } else {
                            this.state = State::Ready;
                            this.refresh(cx);
                        }
                    })),
                );
            }
            return d.into_any_element();
        }
        let mut sections = segments(&theme);
        let all = [
            (Section::Containers, "Containers"),
            (Section::Resources(ResourceKind::Images), "Images"),
            (Section::Resources(ResourceKind::Volumes), "Volumes"),
            (Section::Resources(ResourceKind::Networks), "Networks"),
        ];
        for (i, (s, label)) in all.into_iter().enumerate() {
            sections = sections.child(
                segment(
                    ("docker-section", i),
                    label,
                    self.section == s,
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_section(s, cx))),
            );
        }
        let mut left = div()
            .w(px(380.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.0))
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .child(crate::chrome::section_header(
                        if self.sudo {
                            "Docker (through sudo)"
                        } else {
                            "Docker"
                        },
                        &theme,
                    )),
            )
            .child(div().px(px(10.0)).child(sections));
        let right = match self.section {
            Section::Containers => {
                let mut filters = segments(&theme);
                for (i, f) in ContainerFilter::ALL.into_iter().enumerate() {
                    filters = filters.child(
                        segment(
                            ("docker-filter", i),
                            f.label(),
                            self.filter == f,
                            true,
                            &theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.filter = f;
                            cx.notify();
                        })),
                    );
                }
                left = left
                    .child(div().px(px(10.0)).child(filters))
                    .child(div().px(px(10.0)).child(self.search.clone()))
                    .child(self.container_list(&theme, cx).flex_1().min_h_0());
                match self.selected().cloned() {
                    Some(c) => self.container_detail(&c, &theme, cx),
                    None => div()
                        .flex_1()
                        .p(px(14.0))
                        .children(self.note_line(&theme))
                        .child(caption("Pick a container.", &theme)),
                }
            }
            Section::Resources(kind) => {
                left = left.child(div().px(px(14.0)).child(caption(
                    "Sizes and what uses each one. Prune removes the ones nothing uses.",
                    &theme,
                )));
                self.resources_pane(kind, &theme, cx)
            }
        };
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .child(left)
            .child(right)
            .into_any_element()
    }
}
