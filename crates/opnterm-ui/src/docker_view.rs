// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tool of an SSH host (#106), in the layout of mockup
//! `ToolDocker`: Containers (a table per Compose stack, with Restart stack,
//! Pull & redeploy and Down), Stacks, Images, Volumes and Networks tabs,
//! and the selected container's logs docked below. Its containers grouped
//! by Compose project, filtered and searched, with state, uptime, ports and use;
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
    /// One row per Compose project, with its actions.
    Stacks,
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
    /// The Prune… menu of the Containers and Stacks tabs is open.
    prune_menu: bool,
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
            prune_menu: false,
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
        self.prune_menu = false;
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

    /// "Pull & redeploy": pulls the stack's images, then brings it up
    /// again with them (`up -d` recreates what changed).
    fn redeploy(&mut self, p: Project, cx: &mut Context<Self>) {
        let (p1, p2) = (p.clone(), p.clone());
        self.change(
            move |a| {
                let pull = project_command(ProjectAction::Pull, &p1, a)?;
                let up = project_command(ProjectAction::Up, &p1, a)?;
                Some(format!("{pull} && {up}"))
            },
            format!("Pulling and redeploying {}\u{2026}", p.name),
            move |_| format!("Pulled and redeployed {}.", p2.name),
            (
                format!("Pull & redeploy {}", p.name),
                Again::Project {
                    name: p.name.clone(),
                    action: ProjectAction::Pull,
                },
            ),
            cx,
        );
    }

    fn prune(&mut self, kind: ResourceKind, cx: &mut Context<Self>) {
        self.prune_menu = false;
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

    /// The column titles of a stack's table.
    fn table_head(theme: &Theme) -> gpui::Div {
        let h = |t: &'static str, w: Option<f32>| {
            let d = div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(t);
            match w {
                Some(w) => d.w(px(w)).flex_shrink_0(),
                None => d.flex_1().min_w(px(160.0)),
            }
        };
        div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(h("CONTAINER", None))
            .child(h("STATE", Some(150.0)))
            .child(h("PORTS", Some(140.0)))
            .child(h("CPU", Some(56.0)))
            .child(h("MEMORY", Some(84.0)))
            .child(div().w(px(150.0)).flex_shrink_0())
    }

    /// A stack's buttons: Restart stack, Pull & redeploy and Down (the
    /// Stacks tab also has Up and Pull).
    fn stack_buttons(
        &self,
        gi: usize,
        p: &Project,
        all: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        #[derive(Clone, Copy)]
        enum B {
            Up,
            Restart,
            Pull,
            Redeploy,
            Down,
        }
        let mut list = Vec::new();
        if all {
            list.push((B::Up, "Up"));
        }
        list.push((B::Restart, "Restart stack"));
        if all {
            list.push((B::Pull, "Pull"));
        }
        list.push((B::Redeploy, "Pull & redeploy"));
        list.push((B::Down, "Down"));
        let mut row = div().flex().flex_row().flex_shrink_0().gap(px(6.0));
        for (ai, (b, label)) in list.into_iter().enumerate() {
            let p = p.clone();
            let btn = button(
                ("docker-proj", gi * 10 + ai),
                label,
                ButtonKind::Secondary,
                theme,
            )
            .h(px(24.0))
            .px(px(8.0))
            .text_size(px(11.0));
            row = row.child(if self.busy {
                disabled(btn)
            } else {
                btn.on_click(cx.listener(move |this, _, _, cx| match b {
                    B::Up => this.project_action(ProjectAction::Up, p.clone(), cx),
                    B::Restart => this.project_action(ProjectAction::Restart, p.clone(), cx),
                    B::Pull => this.project_action(ProjectAction::Pull, p.clone(), cx),
                    B::Redeploy => this.redeploy(p.clone(), cx),
                    B::Down => this.project_action(ProjectAction::Down, p.clone(), cx),
                }))
            });
        }
        row
    }

    /// A link in a row's last column.
    fn row_link(
        id: (&'static str, usize),
        label: &'static str,
        enabled: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let d = div()
            .id(id)
            .text_size(px(11.0))
            .text_color(theme.accent)
            .child(label);
        if enabled {
            d.cursor_pointer().hover(|s| s.text_color(theme.text))
        } else {
            disabled(d)
        }
    }

    /// The Containers tab: a table per Compose stack (then the containers
    /// of none), the selected row lit.
    fn containers_table(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let q = self.search.read(cx).text().to_string();
        let groups = grouped(&self.containers, self.filter, &q);
        let mut list = div()
            .id("docker-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(14.0))
            .px(px(20.0))
            .pb(px(12.0))
            .overflow_y_scroll();
        let mut i = 0usize;
        for (gi, (project, cs)) in groups.iter().enumerate() {
            let mut group = div().flex().flex_col();
            let head = match project {
                Some(p) => div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .pb(px(6.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("\u{25be} {}", p.name)),
                    )
                    .child(caption(
                        format!(
                            "compose \u{b7} {} container{}",
                            cs.len(),
                            if cs.len() == 1 { "" } else { "s" }
                        ),
                        theme,
                    ))
                    .child(div().flex_1())
                    .child(self.stack_buttons(gi, p, false, theme, cx)),
                None if groups.len() > 1 => div()
                    .pb(px(6.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Not in a project"),
                None => div(),
            };
            group = group.child(head).child(Self::table_head(theme));
            for c in cs {
                let on = self.selected.as_ref() == Some(&c.name);
                let (n1, n2, n3) = (c.name.clone(), c.name.clone(), c.name.clone());
                let memory = c
                    .memory
                    .as_deref()
                    .map(|m| m.split(" / ").next().unwrap_or(m).to_string());
                let shell_ok =
                    c.state.up() && c.state != opnterm_core::docker::ContainerState::Paused;
                let restart_ok = ContainerAction::Restart.fits(c) && !self.busy;
                group = group.child(
                    div()
                        .id(("docker-row", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .when(on, |d| d.bg(theme.accent_soft))
                        .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(div().pt(px(4.0)).child(crate::chrome::status_dot(
                                    Self::tone_color(c.state.tone(), theme),
                                    8.0,
                                    theme,
                                )))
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
                                                .when(c.state.problem(), |d| {
                                                    d.text_color(theme.danger)
                                                })
                                                .child(c.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(c.image.clone()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .w(px(150.0))
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(if c.state.problem() {
                                    theme.danger
                                } else {
                                    theme.text
                                })
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(format!("{} \u{b7} {}", c.state.label(), c.uptime())),
                        )
                        .child(
                            div()
                                .w(px(140.0))
                                .flex_shrink_0()
                                .font_family(theme.mono_font.clone())
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if c.ports.is_empty() {
                                    "\u{2014}".to_string()
                                } else {
                                    c.ports.clone()
                                }),
                        )
                        .child(
                            div()
                                .w(px(56.0))
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .child(c.cpu.clone().unwrap_or_else(|| "\u{2014}".into())),
                        )
                        .child(
                            div()
                                .w(px(84.0))
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .child(memory.unwrap_or_else(|| "\u{2014}".into())),
                        )
                        .child(
                            div()
                                .w(px(150.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap(px(10.0))
                                .child(
                                    Self::row_link(("docker-logs-link", i), "Logs", true, theme)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.select(n1.clone(), cx);
                                            this.set_pane(Pane::Logs, cx);
                                        })),
                                )
                                .child({
                                    let l = Self::row_link(
                                        ("docker-shell-link", i),
                                        "Shell",
                                        shell_ok,
                                        theme,
                                    );
                                    if shell_ok {
                                        l.on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.select(n2.clone(), cx);
                                            this.shell(cx);
                                        }))
                                    } else {
                                        l
                                    }
                                })
                                .child({
                                    let l = Self::row_link(
                                        ("docker-restart-link", i),
                                        "Restart",
                                        restart_ok,
                                        theme,
                                    );
                                    if restart_ok {
                                        l.on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.select(n3.clone(), cx);
                                            this.container_action(ContainerAction::Restart, cx);
                                        }))
                                    } else {
                                        l
                                    }
                                }),
                        )
                        .on_click({
                            let name = c.name.clone();
                            cx.listener(move |this, _, _, cx| this.select(name.clone(), cx))
                        }),
                );
                i += 1;
            }
            list = list.child(group);
        }
        if i == 0 {
            list = list.child(div().py(px(8.0)).child(caption(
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

    /// The Stacks tab: one row per Compose project with all its actions.
    fn stacks_table(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let q = self.search.read(cx).text().to_string();
        let groups = grouped(&self.containers, ContainerFilter::All, &q);
        let mut list = div()
            .id("docker-stacks")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(20.0))
            .pb(px(12.0))
            .overflow_y_scroll();
        let mut n = 0;
        for (gi, (project, cs)) in groups.iter().enumerate() {
            let Some(p) = project else { continue };
            n += 1;
            let running = cs.iter().filter(|c| c.state.up()).count();
            let problems = cs.iter().filter(|c| c.state.problem()).count();
            let mut summary = format!(
                "{} container{} \u{b7} {running} running",
                cs.len(),
                if cs.len() == 1 { "" } else { "s" }
            );
            if problems > 0 {
                summary.push_str(&format!(" \u{b7} {problems} with problems"));
            }
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::chrome::status_dot(
                        if problems > 0 {
                            theme.danger
                        } else if running == cs.len() {
                            theme.success
                        } else {
                            theme.warning
                        },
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
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(p.name.clone()),
                            )
                            .child(caption(summary, theme)),
                    )
                    .child(self.stack_buttons(gi, p, true, theme, cx)),
            );
        }
        if n == 0 {
            list = list.child(div().py(px(8.0)).child(caption(
                if self.containers.is_empty() {
                    "No containers on this host."
                } else {
                    "No Compose stacks here."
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

    /// The log toolbar: line count, follow, timestamps, refresh, download
    /// and the search.
    fn logs_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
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
            .h(px(26.0))
        };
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
            .child(
                toggle("docker-ts", "Timestamps", self.timestamps).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.timestamps = !this.timestamps;
                        cx.notify();
                    },
                )),
            )
            .child(
                button(
                    "docker-logs-refresh",
                    "Refresh",
                    ButtonKind::Secondary,
                    theme,
                )
                .h(px(26.0))
                .on_click(cx.listener(|this, _, _, cx| this.load_logs(cx))),
            )
            .child(
                button("docker-download", "Download", ButtonKind::Secondary, theme)
                    .h(px(26.0))
                    .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(self.log_search.clone()),
            )
    }

    fn logs_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let q = self.log_search.read(cx).text().to_string();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8.0))
            .child(self.logs_toolbar(theme, cx))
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

    /// The selected container's dock below the table: its name, actions,
    /// and Logs (follow, search, timestamps, download), Stats or Inspect.
    fn dock(&self, c: &Container, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut actions = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, a) in ContainerAction::ALL.into_iter().enumerate() {
            let b = button(("docker-act", i), a.label(), ButtonKind::Secondary, theme)
                .h(px(24.0))
                .px(px(8.0))
                .text_size(px(11.0));
            actions = actions.child(if a.fits(c) && !self.busy {
                b.on_click(cx.listener(move |this, _, _, cx| this.container_action(a, cx)))
            } else {
                disabled(b)
            });
        }
        let shell = button("docker-shell", "Shell", ButtonKind::Primary, theme)
            .h(px(24.0))
            .px(px(8.0))
            .text_size(px(11.0));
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
        let mut facts = format!("{} \u{b7} {}", c.image, c.status);
        if let (Some(p), Some(s)) = (&c.project, &c.service) {
            facts.push_str(&format!(" \u{b7} {} \u{b7} {s}", p.name));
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
            .h(px(330.0))
            .flex_shrink_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(20.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(c.name.clone())),
                    )
                    .child(caption(
                        if self.pane == Pane::Logs && self.follow {
                            "logs \u{b7} following".to_string()
                        } else {
                            match self.pane {
                                Pane::Logs => "logs",
                                Pane::Stats => "stats",
                                Pane::Inspect => "inspect",
                            }
                            .to_string()
                        },
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(facts)),
                    )
                    .child(div().w(px(230.0)).flex_shrink_0().child(panes)),
            )
            .child(actions)
            .children(self.note_line(theme))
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
        let prune = button(
            "docker-prune",
            "Prune\u{2026}",
            ButtonKind::Secondary,
            theme,
        )
        .h(px(28.0));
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

impl DockerView {
    /// "4 containers · 1 restarting", or the stacks' count.
    fn counts_text(&self) -> String {
        match self.section {
            Section::Containers => {
                let n = self.containers.len();
                let restarting = self
                    .containers
                    .iter()
                    .filter(|c| c.state == opnterm_core::docker::ContainerState::Restarting)
                    .count();
                let mut t = format!("{n} container{}", if n == 1 { "" } else { "s" });
                if restarting > 0 {
                    t.push_str(&format!(" \u{b7} {restarting} restarting"));
                }
                t
            }
            Section::Stacks => {
                let mut names: Vec<&str> = self
                    .containers
                    .iter()
                    .filter_map(|c| c.project.as_ref().map(|p| p.name.as_str()))
                    .collect();
                names.sort_unstable();
                names.dedup();
                format!(
                    "{} stack{}",
                    names.len(),
                    if names.len() == 1 { "" } else { "s" }
                )
            }
            Section::Resources(_) => String::new(),
        }
    }

    /// "Prune…" on the Containers and Stacks tabs: which kind to prune.
    fn prune_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let btn = button(
            "docker-prune-menu",
            "Prune\u{2026}",
            ButtonKind::Secondary,
            theme,
        )
        .h(px(28.0));
        let btn = if self.busy {
            disabled(btn)
        } else {
            btn.on_click(cx.listener(|this, _, _, cx| {
                this.prune_menu = !this.prune_menu;
                cx.notify();
            }))
        };
        let mut wrap = div().relative().flex_shrink_0().child(btn);
        if self.prune_menu {
            let mut list = div()
                .id("docker-prune-list")
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(160.0))
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.prune_menu = false;
                    cx.notify();
                }));
            for (i, kind) in ResourceKind::ALL.into_iter().enumerate() {
                list = list.child(
                    div()
                        .id(("docker-prune-item", i))
                        .flex()
                        .items_center()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.accent_soft))
                        .child(format!("Unused {}", kind.label().to_lowercase()))
                        .on_click(cx.listener(move |this, _, _, cx| this.prune(kind, cx))),
                );
            }
            wrap = wrap.child(div().absolute().top(px(32.0)).right_0().child(
                gpui::deferred(gpui::anchored().snap_to_window().child(list)).with_priority(1),
            ));
        }
        wrap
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
            (Section::Stacks, "Stacks"),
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
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.0))
            .px(px(20.0))
            .py(px(12.0))
            .child(div().w(px(400.0)).flex_shrink_0().child(sections));
        let in_list = matches!(self.section, Section::Containers | Section::Stacks);
        if in_list {
            bar = bar.child(
                div()
                    .w(px(240.0))
                    .flex_shrink_0()
                    .child(self.search.clone()),
            );
        }
        if self.section == Section::Containers {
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
            bar = bar.child(div().flex_shrink_0().child(filters));
        }
        bar = bar.child(div().flex_1());
        if self.sudo {
            bar = bar.child(caption("through sudo", &theme));
        }
        bar = bar.child(caption(self.counts_text(), &theme));
        if in_list {
            bar = bar.child(self.prune_button(&theme, cx));
        }
        let body = match self.section {
            Section::Containers => {
                let mut col = div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.containers_table(&theme, cx));
                match self.selected().cloned() {
                    Some(c) => col = col.child(self.dock(&c, &theme, cx)),
                    None => {
                        col = col.child(
                            div()
                                .px(px(20.0))
                                .pb(px(10.0))
                                .children(self.note_line(&theme))
                                .child(caption("Pick a container to read its logs.", &theme)),
                        )
                    }
                }
                col
            }
            Section::Stacks => div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.stacks_table(&theme, cx))
                .children(
                    self.note_line(&theme)
                        .map(|n| div().px(px(20.0)).pb(px(10.0)).child(n)),
                ),
            Section::Resources(kind) => self.resources_pane(kind, &theme, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(body),
            )
            .into_any_element()
    }
}
