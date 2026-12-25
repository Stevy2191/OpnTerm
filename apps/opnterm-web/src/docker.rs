// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tab (#106): a host's containers grouped by Compose project,
//! filtered and searched, with state, uptime, ports and use; container
//! actions (Remove asks first) and project actions (Down asks first); a
//! container's logs (follow live, last N, search, timestamps, download),
//! live stats, inspect (environment values hidden until clicked) and Shell
//! (a terminal tab running `docker exec`); and images, volumes and networks
//! with what uses them, and prune. Commands run on the tab's own SSH
//! connection, built and read by `opnterm_core::docker`: as the user, or
//! through sudo with the host's sudo password when the user may not use
//! Docker.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::docker::{
    Access, Container, ContainerAction, ContainerFilter, ContainerState, DEFAULT_LOG_LINES,
    Inspect, LogLine, NO_DOCKER_STATUS, NO_DOCKER_TEXT, NO_PERMISSION_TEXT, Project, ProjectAction,
    ResourceKind, Resources, Stats, action_command, add_logs, denied, error_text, grouped,
    inspect_command, last_time, list_command, logs_command, logs_file_name, parse_containers,
    parse_inspect, parse_logs, parse_resources, parse_stats, project_command, prune_command,
    prune_done, resources_command, shell_command, shown_logs, stats_command,
};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::run_history::{Again, RunKind};
use opnterm_web_core::proto::approvals::ActionKind;
use opnterm_web_core::session::{self, CommandConn, Net};

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Place, Tab, TabState, Terms, page_ask};

/// The scrolled list and where it was left, so a reload that rebuilds the
/// rows does not send it back to the top (#121).
type Scroll = StoredValue<Option<(web_sys::Element, i32)>, LocalStorage>;

fn track_scroll(scroll: Scroll, ev: web_sys::Event) {
    let el = event_target::<web_sys::Element>(&ev);
    let top = el.scroll_top();
    scroll.set_value(Some((el, top)));
}

fn restore_scroll(scroll: Scroll) {
    if let Some((el, top)) = scroll.get_value() {
        request_animation_frame(move || el.set_scroll_top(top));
    }
}

/// Log lines kept while following.
const KEEP_LINES: usize = 10_000;

thread_local! {
    /// The connection of each Docker tab.
    static CONNS: RefCell<HashMap<u32, Rc<CommandConn>>> = RefCell::new(HashMap::new());
}

fn conn(id: u32) -> Option<Rc<CommandConn>> {
    CONNS.with(|c| c.borrow().get(&id).cloned())
}

/// Ends tab `id`'s connection, if it is a Docker tab with one.
pub(crate) fn close(id: u32) {
    if let Some(c) = CONNS.with(|c| c.borrow_mut().remove(&id)) {
        leptos::task::spawn_local(async move { c.close().await });
    }
}

/// Opens the Docker tab of `host`, where `place` says.
pub(crate) fn open(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    let Some(name) = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
    else {
        ctx.error
            .set(Some("The vault is busy. Try again in a moment.".into()));
        return;
    };
    ctx.error.set(None);
    terms.add_tab(
        Tab {
            id: 0,
            title: format!("Docker: {name}"),
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: false,
            tmux_list: None,
            services: false,
            docker: true,
            editor: None,
            unsaved: false,
            run: None,
            server: None,
            parent: None,
        },
        place,
        |_| {},
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    Ready,
    NoDocker,
    Denied,
    Closed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Containers,
    Stacks,
    Resources(ResourceKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Logs,
    Stats,
    Inspect,
}

type Ran = Result<(String, Option<u32>), String>;

/// One Docker tab's state; every field is a handle, so this is `Copy`.
#[derive(Clone, Copy)]
struct Dk {
    id: u32,
    workspace: WorkspaceId,
    host: HostId,
    ctx: Ctx,
    terms: Terms,
    phase: RwSignal<Phase>,
    sudo: RwSignal<bool>,
    section: RwSignal<Section>,
    containers: RwSignal<Vec<Container>>,
    resources: RwSignal<Option<Resources>>,
    filter: RwSignal<ContainerFilter>,
    search: RwSignal<String>,
    selected: RwSignal<Option<String>>,
    pane: RwSignal<Pane>,
    logs: RwSignal<Vec<LogLine>>,
    lines: RwSignal<u32>,
    follow: RwSignal<bool>,
    timestamps: RwSignal<bool>,
    log_search: RwSignal<String>,
    stats: RwSignal<Option<Stats>>,
    inspect: RwSignal<Option<Inspect>>,
    revealed: RwSignal<HashSet<String>>,
    note: RwSignal<Option<(String, bool)>>,
    busy: RwSignal<bool>,
    live_busy: RwSignal<bool>,
    listing: RwSignal<bool>,
    scroll: Scroll,
    /// The container whose \u{22ef} menu is open, and Prune\u{2026}'s.
    menu: RwSignal<Option<String>>,
    prune_menu: RwSignal<bool>,
}

impl Dk {
    fn alive(self) -> bool {
        self.phase.try_get_untracked().is_some()
    }

    fn password(self) -> Option<String> {
        self.ctx
            .with_workspace(self.workspace, |w| {
                w.host(self.host).and_then(|h| {
                    opnterm_web_core::core::inherit::sudo_password_in(h, &w.folders)
                        .map(|p| p.expose().to_string())
                })
            })
            .flatten()
    }

    fn access(self) -> Access {
        match self.password().filter(|_| self.sudo.get_untracked()) {
            Some(p) => Access::sudo(&p),
            None => Access::user(),
        }
    }

    fn start(self) {
        let planned = self
            .ctx
            .with_workspace(self.workspace, |w| plan(w, self.host, &[]));
        let p = match planned {
            Some(Ok(p)) => p,
            Some(Err(e)) => return self.failed(e.to_string()),
            None => return self.failed("The vault is busy. Try again in a moment.".into()),
        };
        let Some(shared) = self
            .ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.shared()))
        else {
            return self.failed("The vault is busy. Try again in a moment.".into());
        };
        let net = Net {
            client: Rc::new(crate::app::client()),
            shared,
        };
        let ask = page_ask(self.ctx, self.terms, self.workspace, self.id);
        leptos::task::spawn_local(async move {
            let opened = session::open_commands(&net, &p, ask).await;
            if !self.alive() {
                if let Ok(c) = opened {
                    c.close().await;
                }
                return;
            }
            match opened {
                Ok(c) => {
                    CONNS.with(|m| m.borrow_mut().insert(self.id, Rc::new(c)));
                    self.refresh().await;
                }
                Err(e) => self.failed(e),
            }
        });
    }

    fn failed(self, why: String) {
        self.terms.set_state(self.id, TabState::Closed(why.clone()));
        self.phase.set(Phase::Closed(why));
    }

    /// Runs `command`; `None` when the tab has no connection (any more).
    async fn run_once(self, command: String) -> Option<Ran> {
        let c = conn(self.id)?;
        let r = c.run(&command).await;
        if !self.alive() {
            return None;
        }
        if let Err(e) = &r
            && c.closed()
        {
            self.failed(e.clone());
            return None;
        }
        Some(r)
    }

    /// Runs the command `make` builds; when the user may not use Docker
    /// and a sudo password is saved, switches to sudo and runs it again.
    async fn run(self, make: impl Fn(&Access) -> Option<String>) -> Option<Ran> {
        let r = self.run_once(make(&self.access())?).await?;
        let switch = matches!(&r, Ok((out, s)) if *s != Some(0) && denied(out))
            && !self.sudo.get_untracked()
            && self.password().is_some();
        if !switch {
            return Some(r);
        }
        self.sudo.set(true);
        self.run_once(make(&self.access())?).await
    }

    async fn refresh(self) {
        if self.listing.get_untracked() {
            return;
        }
        self.listing.set(true);
        let r = self.run(|a| Some(list_command(a))).await;
        let _ = self.listing.try_set(false);
        match r {
            Some(Ok((_, Some(NO_DOCKER_STATUS)))) => {
                self.terms.set_state(self.id, TabState::Open);
                self.phase.set(Phase::NoDocker);
            }
            Some(Ok((out, _))) => {
                let list = parse_containers(&out);
                self.terms.set_state(self.id, TabState::Open);
                if list.is_empty() && denied(&out) {
                    self.phase.set(Phase::Denied);
                    return;
                }
                let first = list.first().map(|c| c.name.clone());
                self.containers.set(list);
                restore_scroll(self.scroll);
                self.phase.set(Phase::Ready);
                if self.selected.get_untracked().is_none()
                    && let Some(n) = first
                {
                    self.select(n);
                }
                if let Section::Resources(_) = self.section.get_untracked() {
                    self.load_resources().await;
                }
            }
            Some(Err(e)) => self.note.set(Some((e, true))),
            None => {}
        }
    }

    fn reload(self) {
        if matches!(self.phase.get_untracked(), Phase::Ready | Phase::Denied) {
            leptos::task::spawn_local(async move { self.refresh().await });
        }
    }

    fn current(self) -> Option<Container> {
        let n = self.selected.get()?;
        self.containers
            .with(|l| l.iter().find(|c| c.name == n).cloned())
    }

    fn current_untracked(self) -> Option<Container> {
        let n = self.selected.get_untracked()?;
        self.containers
            .with_untracked(|l| l.iter().find(|c| c.name == n).cloned())
    }

    fn select(self, name: String) {
        if self.selected.get_untracked().as_ref() == Some(&name) {
            return;
        }
        self.selected.set(Some(name));
        self.logs.set(Vec::new());
        self.follow.set(false);
        self.stats.set(None);
        self.inspect.set(None);
        self.revealed.set(HashSet::new());
        self.note.set(None);
        self.load_pane();
    }

    fn set_pane(self, pane: Pane) {
        self.pane.set(pane);
        self.load_pane();
    }

    fn load_pane(self) {
        let Some(name) = self.selected.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            match self.pane.get_untracked() {
                Pane::Logs => self.load_logs(name).await,
                Pane::Stats => self.load_stats(name).await,
                Pane::Inspect => {
                    let r = self.run(|a| inspect_command(&name, a)).await;
                    if let Some(Ok((out, status))) = r
                        && self.selected.get_untracked() == Some(name)
                    {
                        let i = parse_inspect(&out);
                        if i.is_none() {
                            self.note.set(Some((error_text(&out, status), true)));
                        }
                        self.inspect.set(i);
                    }
                }
            }
        });
    }

    async fn load_logs(self, name: String) {
        let lines = self.lines.get_untracked();
        let Some(r) = self.run(|a| logs_command(&name, lines, None, a)).await else {
            return;
        };
        if self.selected.get_untracked().as_ref() != Some(&name) {
            return;
        }
        match r {
            Ok((out, Some(0) | None)) => self.logs.set(parse_logs(&out)),
            Ok((out, status)) => self.note.set(Some((error_text(&out, status), true))),
            Err(e) => self.note.set(Some((e, true))),
        }
    }

    fn reload_logs(self) {
        if let Some(n) = self.selected.get_untracked() {
            leptos::task::spawn_local(async move { self.load_logs(n).await });
        }
    }

    async fn load_stats(self, name: String) {
        self.live_busy.set(true);
        let r = self.run(|a| stats_command(&name, a)).await;
        let _ = self.live_busy.try_set(false);
        if let Some(Ok((out, _))) = r
            && self.selected.get_untracked() == Some(name)
        {
            self.stats.set(parse_stats(&out));
        }
    }

    /// Every 2 seconds: new log lines while following, or the stats.
    fn live_tick(self) {
        if self.live_busy.get_untracked()
            || self.busy.get_untracked()
            || self.section.get_untracked() != Section::Containers
            || self.phase.get_untracked() != Phase::Ready
        {
            return;
        }
        let Some(name) = self.selected.get_untracked() else {
            return;
        };
        match self.pane.get_untracked() {
            Pane::Stats => leptos::task::spawn_local(async move { self.load_stats(name).await }),
            Pane::Logs if self.follow.get_untracked() => {
                let since = self
                    .logs
                    .with_untracked(|l| last_time(l).map(str::to_string));
                let lines = self.lines.get_untracked();
                self.live_busy.set(true);
                leptos::task::spawn_local(async move {
                    let r = self
                        .run(|a| logs_command(&name, lines, since.as_deref(), a))
                        .await;
                    let _ = self.live_busy.try_set(false);
                    if let Some(Ok((out, Some(0) | None))) = r
                        && self.selected.get_untracked() == Some(name)
                    {
                        let new = parse_logs(&out);
                        if !new.is_empty() {
                            self.logs.update(|l| add_logs(l, new, KEEP_LINES));
                        }
                    }
                });
            }
            _ => {}
        }
    }

    async fn load_resources(self) {
        match self.run(|a| Some(resources_command(a))).await {
            Some(Ok((out, _))) => {
                let r = self.containers.with_untracked(|c| parse_resources(&out, c));
                self.resources.set(Some(r));
            }
            Some(Err(e)) => self.note.set(Some((e, true))),
            None => {}
        }
    }

    fn set_section(self, s: Section) {
        self.section.set(s);
        self.note.set(None);
        if matches!(s, Section::Resources(_)) && self.resources.get_untracked().is_none() {
            leptos::task::spawn_local(async move { self.load_resources().await });
        }
    }

    /// Runs a command that changes something, says how it went, lists again.
    /// `title` and `again` are what the run history keeps (#108).
    fn change(
        self,
        make: impl Fn(&Access) -> Option<String> + 'static,
        working: String,
        done: impl FnOnce(&str) -> String + 'static,
        (title, again): (String, Again),
    ) {
        self.busy.set(true);
        self.note.set(Some((working, false)));
        // A rule may hold it until someone approves (#110).
        let item =
            crate::approvals::Item::new(self.workspace, self.host, ActionKind::Docker, &title)
                .again(again.clone());
        let mut entry = crate::run_book::action(
            self.ctx,
            RunKind::Docker,
            &title,
            self.workspace,
            self.host,
            Some(again),
        );
        leptos::task::spawn_local(async move {
            let approved = match crate::approvals::gate(self.ctx, vec![item]).await {
                Ok(ids) => ids,
                Err(why) => {
                    self.note.set(Some((why, true)));
                    self.busy.set(false);
                    return;
                }
            };
            let Some(r) = self.run(make).await else {
                return;
            };
            crate::approvals::ran(self.ctx, approved);
            entry.action_result(&r, opnterm_web_core::browser::unix_ms());
            crate::run_book::log(self.ctx, entry);
            self.note.set(Some(match r {
                Ok((out, Some(0) | None)) => (done(&out), false),
                Ok((out, status)) => (error_text(&out, status), true),
                Err(e) => (e, true),
            }));
            self.busy.set(false);
            self.resources.set(None);
            self.refresh().await;
            if let Section::Resources(_) = self.section.get_untracked() {
                self.load_resources().await;
            }
        });
    }

    fn asked(self, question: Option<(String, String)>, label: &str, go: impl FnOnce() + 'static) {
        match question {
            Some((title, body)) => ask_then(Ask::new(&title, &body, label, true), go),
            None => go(),
        }
    }

    fn container_action(self, action: ContainerAction) {
        let Some(c) = self.current_untracked() else {
            return;
        };
        self.asked(action.confirm(&c), action.label(), move || {
            let id = c.id.clone();
            let kept = (
                format!("{} {}", action.label(), c.name),
                Again::Container {
                    name: c.name.clone(),
                    action,
                },
            );
            self.change(
                move |a| action_command(action, &id, a),
                format!("{}\u{2026}", action.label()),
                move |_| action.done_text(&c),
                kept,
            );
        });
    }

    fn project_action(self, action: ProjectAction, p: Project) {
        self.asked(action.confirm(&p), action.label(), move || {
            let p1 = p.clone();
            let kept = (
                format!("{} {}", action.label(), p.name),
                Again::Project {
                    name: p.name.clone(),
                    action,
                },
            );
            self.change(
                move |a| project_command(action, &p1, a),
                format!("{} {}\u{2026}", action.label(), p.name),
                move |_| action.done_text(&p),
                kept,
            );
        });
    }

    /// Pull & redeploy: the stack's images pulled, then brought up again.
    fn redeploy(self, p: Project) {
        let name = p.name.clone();
        self.change(
            move |a| {
                Some(format!(
                    "{} && {}",
                    project_command(ProjectAction::Pull, &p, a)?,
                    project_command(ProjectAction::Up, &p, a)?
                ))
            },
            format!("Pulling and redeploying {name}\u{2026}"),
            {
                let name = name.clone();
                move |_| format!("Pulled and redeployed {name}.")
            },
            (
                format!("Pull & redeploy {name}"),
                Again::Project {
                    name,
                    action: ProjectAction::Pull,
                },
            ),
        );
    }

    fn prune(self, kind: ResourceKind) {
        self.asked(Some(kind.prune_question()), "Remove", move || {
            self.change(
                move |a| Some(prune_command(kind, a)),
                "Removing\u{2026}".into(),
                move |out| prune_done(kind, out),
                (
                    format!("Remove unused {}", kind.label().to_lowercase()),
                    Again::Prune { kind },
                ),
            );
        });
    }

    fn shell(self) {
        let Some(c) = self.current_untracked() else {
            return;
        };
        let Some(command) = shell_command(&c.name, self.sudo.get_untracked()) else {
            return;
        };
        let host = self
            .ctx
            .with_workspace(self.workspace, |w| {
                w.host(self.host).map(|h| h.name.clone())
            })
            .flatten()
            .unwrap_or_default();
        crate::terminal::open_host_running(
            self.ctx,
            self.terms,
            self.workspace,
            self.host,
            command,
            format!("{host}: {}", c.name),
        );
    }

    fn download(self) {
        let Some(name) = self.selected.get_untracked() else {
            return;
        };
        let text = self.logs.with_untracked(|l| {
            shown_logs(l, "", self.timestamps.get_untracked()).join("\n") + "\n"
        });
        if let Err(e) =
            opnterm_web_core::transfer::save_bytes(&logs_file_name(&name), text.as_bytes())
        {
            self.note
                .set(Some((format!("Could not save the log: {e}"), true)));
        }
    }
}

fn dot_class(s: &ContainerState) -> &'static str {
    match s.tone() {
        "ok" => "svc-dot ok",
        "err" => "svc-dot bad",
        "warn" => "svc-dot warn",
        _ => "svc-dot",
    }
}

#[component]
pub(crate) fn DockerView(id: u32, workspace: WorkspaceId, host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let host_name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default();
    let dk = Dk {
        id,
        workspace,
        host,
        ctx,
        terms,
        phase: RwSignal::new(Phase::Connecting),
        sudo: RwSignal::new(false),
        section: RwSignal::new(Section::Containers),
        containers: RwSignal::new(Vec::new()),
        resources: RwSignal::new(None),
        filter: RwSignal::new(ContainerFilter::All),
        search: RwSignal::new(String::new()),
        selected: RwSignal::new(None),
        pane: RwSignal::new(Pane::Logs),
        logs: RwSignal::new(Vec::new()),
        lines: RwSignal::new(DEFAULT_LOG_LINES),
        follow: RwSignal::new(false),
        timestamps: RwSignal::new(false),
        log_search: RwSignal::new(String::new()),
        stats: RwSignal::new(None),
        inspect: RwSignal::new(None),
        revealed: RwSignal::new(HashSet::new()),
        note: RwSignal::new(None),
        busy: RwSignal::new(false),
        live_busy: RwSignal::new(false),
        listing: RwSignal::new(false),
        scroll: StoredValue::new_local(None),
        menu: RwSignal::new(None),
        prune_menu: RwSignal::new(false),
    };
    dk.start();
    if let Ok(h) = set_interval_with_handle(move || dk.reload(), Duration::from_secs(10)) {
        on_cleanup(move || h.clear());
    }
    if let Ok(h) = set_interval_with_handle(move || dk.live_tick(), Duration::from_secs(2)) {
        on_cleanup(move || h.clear());
    }

    let text_input = move |sig: RwSignal<String>, label: &'static str| {
        view! {
            <input
                type="text"
                placeholder=label
                aria-label=label
                prop:value=move || sig.get()
                on:input=move |ev| sig.set(event_target_value(&ev))
            />
        }
    };

    // A stack's buttons: Restart stack, Pull & redeploy, Down (asks first),
    // and Up when something of it is not running.
    let stack_buttons = move |p: Project, all_up: bool| {
        let (pr, pp, pd, pu) = (p.clone(), p.clone(), p.clone(), p);
        view! {
            <span class="dk-project-actions">
                <button type="button" class="secondary small" disabled=move || dk.busy.get()
                    on:click=move |_| dk.project_action(ProjectAction::Restart, pr.clone())>
                    "Restart stack"
                </button>
                <button type="button" class="secondary small" disabled=move || dk.busy.get()
                    on:click=move |_| dk.redeploy(pp.clone())>
                    "Pull & redeploy"
                </button>
                <button type="button" class="secondary small" disabled=move || dk.busy.get()
                    on:click=move |_| dk.project_action(ProjectAction::Down, pd.clone())>
                    "Down"
                </button>
                {(!all_up).then(|| view! {
                    <button type="button" class="secondary small" disabled=move || dk.busy.get()
                        on:click=move |_| dk.project_action(ProjectAction::Up, pu.clone())>
                        "Up"
                    </button>
                })}
            </span>
        }
    };

    let container_row = move |c: Container| {
        let name = c.name.clone();
        let on = {
            let n = c.name.clone();
            move || dk.selected.with(|x| x.as_ref() == Some(&n))
        };
        let (cpu, mem) = (
            c.cpu.clone().unwrap_or_else(|| "\u{2014}".into()),
            c.memory
                .as_deref()
                .and_then(|m| m.split(" / ").next())
                .unwrap_or("\u{2014}")
                .to_string(),
        );
        let ports = if c.ports.is_empty() {
            "\u{2014}".to_string()
        } else {
            c.ports.clone()
        };
        let state = format!("{} \u{b7} {}", c.state.label(), c.uptime());
        let (n_logs, n_shell, n_restart, n_menu) =
            (name.clone(), name.clone(), name.clone(), name.clone());
        let can_restart = ContainerAction::Restart.fits(&c);
        let can_shell = c.state.up() && c.state != ContainerState::Paused;
        let key = name.clone();
        let open = {
            let key = key.clone();
            move || dk.menu.get().as_deref() == Some(key.as_str())
        };
        let more = {
            let c = c.clone();
            move || {
                let c = c.clone();
                view! {
                    <div class="menu-backdrop" on:click=move |_| dk.menu.set(None)></div>
                    <div class="job-menu" role="menu">
                        {[
                            ContainerAction::Start,
                            ContainerAction::Stop,
                            ContainerAction::Pause,
                            ContainerAction::Unpause,
                            ContainerAction::Remove,
                        ]
                            .into_iter()
                            .filter(|a| a.fits(&c))
                            .map(|a| {
                                let n = c.name.clone();
                                view! {
                                    <button type="button" role="menuitem"
                                        class=if a == ContainerAction::Remove { "menu-item danger" } else { "menu-item" }
                                        on:click=move |_| {
                                            dk.menu.set(None);
                                            dk.select(n.clone());
                                            dk.container_action(a);
                                        }>
                                        {a.label()}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                }
            }
        };
        view! {
            <tr
                class="svc-row dk-row"
                class:on=on
                class:failed=c.state.problem()
                title=c.image.clone()
                on:click=move |_| dk.select(name.clone())
            >
                <td>
                    <span class=dot_class(&c.state)></span>
                    <span class="svc-name">{c.name.clone()}</span>
                    <div class="muted small dk-image">{c.image.clone()}</div>
                </td>
                <td>{state}</td>
                <td class="mono small">{ports}</td>
                <td class="small">{cpu}</td>
                <td class="small">{mem}</td>
                <td class="dk-row-actions" on:click=move |ev| ev.stop_propagation()>
                    <button type="button" class="ghost small dk-logs-btn"
                        on:click=move |_| {
                            dk.select(n_logs.clone());
                            dk.set_pane(Pane::Logs);
                        }>
                        "Logs"
                    </button>
                    <button type="button" class="ghost small" disabled=!can_shell
                        on:click=move |_| {
                            dk.select(n_shell.clone());
                            dk.shell();
                        }>
                        "Shell"
                    </button>
                    <button type="button" class="ghost small" disabled=move || !can_restart || dk.busy.get()
                        on:click=move |_| {
                            dk.select(n_restart.clone());
                            dk.container_action(ContainerAction::Restart);
                        }>
                        "Restart"
                    </button>
                    <button type="button" class="ghost small dk-more" aria-label=format!("More for {n_menu}")
                        aria-haspopup="menu"
                        on:click=move |_| {
                            let k = key.clone();
                            dk.menu.update(|m| *m = if m.as_deref() == Some(k.as_str()) { None } else { Some(k) });
                        }>
                        "\u{22ef}"
                    </button>
                    <Show when=open.clone()>{more.clone()}</Show>
                </td>
            </tr>
        }
    };

    // The containers, a stack at a time, each with its buttons.
    let list = move || {
        let groups: Vec<(Option<Project>, Vec<Container>)> = dk.containers.with(|l| {
            dk.search.with(|q| {
                grouped(l, dk.filter.get(), q)
                    .into_iter()
                    .map(|(p, cs)| (p.cloned(), cs.into_iter().cloned().collect()))
                    .collect()
            })
        });
        if groups.is_empty() {
            let empty = if dk.containers.with(Vec::is_empty) {
                "No containers on this host."
            } else {
                "No container matches."
            };
            return view! { <p class="muted">{empty}</p> }.into_any();
        }
        let several = groups.len() > 1;
        groups
            .into_iter()
            .map(|(project, cs)| {
                let all_up = cs.iter().all(|c| c.state.up());
                let count = format!(
                    "{}{} container{}",
                    if project.is_some() { "compose \u{b7} " } else { "" },
                    cs.len(),
                    if cs.len() == 1 { "" } else { "s" }
                );
                let head = match project {
                    Some(p) => Some(
                        view! {
                            <div class="dk-project">
                                <b class="dk-project-name">{p.name.clone()}</b>
                                <span class="muted small">{count}</span>
                                <span class="spacer"></span>
                                {stack_buttons(p, all_up)}
                            </div>
                        }
                        .into_any(),
                    ),
                    None if several => Some(
                        view! { <div class="dk-project"><b class="dk-project-name">"Not in a project"</b></div> }
                            .into_any(),
                    ),
                    None => None,
                };
                let rows = cs.into_iter().map(container_row).collect_view();
                view! {
                    <section class="dk-stack">
                        {head}
                        <table class="t dk-table">
                            <thead>
                                <tr>
                                    <th>"CONTAINER"</th>
                                    <th>"STATE"</th>
                                    <th>"PORTS"</th>
                                    <th>"CPU"</th>
                                    <th>"MEMORY"</th>
                                    <th></th>
                                </tr>
                            </thead>
                            <tbody>{rows}</tbody>
                        </table>
                    </section>
                }
                .into_any()
            })
            .collect_view()
            .into_any()
    };

    // The stacks, one row each.
    let stacks = move || {
        let rows: Vec<(Project, usize, usize)> = dk.containers.with(|l| {
            grouped(l, ContainerFilter::All, "")
                .into_iter()
                .filter_map(|(p, cs)| {
                    p.map(|p| {
                        (
                            p.clone(),
                            cs.len(),
                            cs.iter().filter(|c| c.state.up()).count(),
                        )
                    })
                })
                .collect()
        });
        if rows.is_empty() {
            return view! { <p class="muted">"No Compose stacks on this host."</p> }.into_any();
        }
        view! {
            <table class="t dk-table dk-stacks">
                <thead>
                    <tr><th>"STACK"</th><th>"CONTAINERS"</th><th>"RUNNING"</th><th></th></tr>
                </thead>
                <tbody>
                    {rows
                        .into_iter()
                        .map(|(p, n, up)| view! {
                            <tr class="dk-stack-row">
                                <td><b>{p.name.clone()}</b></td>
                                <td>{n}</td>
                                <td>{format!("{up} of {n}")}</td>
                                <td class="dk-row-actions">{stack_buttons(p, up == n)}</td>
                            </tr>
                        })
                        .collect_view()}
                </tbody>
            </table>
        }
        .into_any()
    };

    // "4 containers · 1 restarting".
    let counts = move || {
        dk.containers.with(|l| {
            let restarting = l
                .iter()
                .filter(|c| c.state == ContainerState::Restarting)
                .count();
            let mut s = format!(
                "{} container{}",
                l.len(),
                if l.len() == 1 { "" } else { "s" }
            );
            if restarting > 0 {
                s.push_str(&format!(" \u{b7} {restarting} restarting"));
            }
            s
        })
    };

    let logs = move || {
        view! {
            <div class="svc-logbar">
                <select
                    aria-label="Lines"
                    on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse() {
                            dk.lines.set(n);
                            dk.reload_logs();
                        }
                    }
                >
                    {[100u32, 200, 500, 1000]
                        .into_iter()
                        .map(|n| view! {
                            <option value=n.to_string() selected=move || dk.lines.get() == n>
                                {format!("Last {n} lines")}
                            </option>
                        })
                        .collect_view()}
                </select>
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || dk.follow.get()
                        on:change=move |ev| dk.follow.set(event_target_checked(&ev))
                    />
                    "Follow live"
                </label>
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || dk.timestamps.get()
                        on:change=move |ev| dk.timestamps.set(event_target_checked(&ev))
                    />
                    "Timestamps"
                </label>
                <button type="button" class="secondary small" on:click=move |_| dk.reload_logs()>
                    "Refresh"
                </button>
                <button type="button" class="secondary small" on:click=move |_| dk.download()>
                    "Download"
                </button>
            </div>
            <div class="svc-logbar">{text_input(dk.log_search, "Search the log")}</div>
            <pre class="svc-pre dk-logs">
                {move || {
                    let text = dk.logs.with(|l| {
                        dk.log_search
                            .with(|q| shown_logs(l, q, dk.timestamps.get()).join("\n"))
                    });
                    if text.is_empty() { "No log lines.".to_string() } else { text }
                }}
            </pre>
        }
    };

    let stats = move || {
        match dk.stats.get() {
        Some(s) => view! {
            <dl class="svc-detail dk-stats">
                {s.rows().into_iter().map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> }).collect_view()}
            </dl>
        }
        .into_any(),
        None => {
            let up = dk.current().is_some_and(|c| c.state.up());
            view! {
                <p class="muted">{if up { "Reading the stats\u{2026}" } else { "It is not running." }}</p>
            }
            .into_any()
        }
    }
    };

    let inspect = move || {
        let Some(i) = dk.inspect.get() else {
            return view! { <p class="muted">"Reading the container\u{2026}"</p> }.into_any();
        };
        let facts = [
            ("Image", i.image.clone()),
            ("Command", i.command.clone()),
            ("Created", i.created.clone()),
            ("Started", i.started.clone()),
            ("Restart policy", i.restart_policy.clone()),
            ("Restarts", i.restarts.to_string()),
        ];
        let env = i
            .env
            .iter()
            .map(|(k, v)| {
                let (key, k2, v) = (k.clone(), k.clone(), v.clone());
                let shown = move || dk.revealed.with(|r| r.contains(&k2));
                let hidden = shown.clone();
                view! {
                    <li
                        class="dk-env"
                        title="Click to show or hide the value"
                        on:click=move |_| dk.revealed.update(|r| {
                            if !r.remove(&key) {
                                r.insert(key.clone());
                            }
                        })
                    >
                        {format!("{k}=")}
                        <span class:muted=move || !hidden()>
                            {move || if shown() { v.clone() } else { "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}".into() }}
                        </span>
                    </li>
                }
            })
            .collect_view();
        let items = |l: &[String]| {
            if l.is_empty() {
                view! { <p class="muted small">"None."</p> }.into_any()
            } else {
                view! { <ul class="dk-plain">{l.iter().map(|m| view! { <li>{m.clone()}</li> }).collect_view()}</ul> }
                    .into_any()
            }
        };
        view! {
            <dl class="svc-detail">
                {facts.into_iter().map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> }).collect_view()}
            </dl>
            <h4>"Environment"</h4>
            <ul class="dk-plain dk-mono">{env}</ul>
            <h4>"Mounts"</h4>
            {items(&i.mounts)}
            <h4>"Networks"</h4>
            {items(&i.networks)}
            <h4>"Labels"</h4>
            <dl class="svc-detail">
                {i.labels.iter().map(|(k, v)| view! { <dt>{k.clone()}</dt><dd>{v.clone()}</dd> }).collect_view()}
            </dl>
        }
        .into_any()
    };

    // Redraws only when another container is picked, not on every refresh
    // of the list (that would clear the log's inputs).
    let picked = Memo::new(move |_| dk.selected.get());
    let detail = move || {
        let name = picked.get()?;
        let actions = ContainerAction::ALL
            .into_iter()
            .map(|a| {
                let fits = move || dk.current().is_some_and(|c| a.fits(&c));
                view! {
                    <button
                        type="button"
                        class="secondary small"
                        disabled=move || !fits() || dk.busy.get()
                        on:click=move |_| dk.container_action(a)
                    >
                        {a.label()}
                    </button>
                }
            })
            .collect_view();
        let can_shell = move || {
            dk.current()
                .is_some_and(|c| c.state.up() && c.state != ContainerState::Paused)
        };
        let facts = move || {
            let Some(c) = dk.current() else {
                return Vec::new();
            };
            let mut f = vec![("Image", c.image.clone()), ("Status", c.status.clone())];
            if !c.ports.is_empty() {
                f.push(("Ports", c.ports.clone()));
            }
            if let (Some(p), Some(s)) = (&c.project, &c.service) {
                f.push(("Compose", format!("{} \u{b7} {s}", p.name)));
            }
            f
        };
        let tab = move |p: Pane, label: &'static str| {
            view! {
                <button
                    type="button"
                    class="seg"
                    class:on=move || dk.pane.get() == p
                    on:click=move |_| dk.set_pane(p)
                >
                    {label}
                </button>
            }
        };
        Some(view! {
            <h3>{name}</h3>
            <dl class="svc-detail">
                {move || facts().into_iter().map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> }).collect_view()}
            </dl>
            <div class="actions">
                {actions}
                <button
                    type="button"
                    class="small dk-shell"
                    disabled=move || !can_shell()
                    on:click=move |_| dk.shell()
                >
                    "Shell"
                </button>
            </div>
            {move || dk.note.get().map(|(t, err)| view! {
                <p class=if err { "err small" } else { "muted small" }>{t}</p>
            })}
            <div class="segs">
                {tab(Pane::Logs, "Logs")}
                {tab(Pane::Stats, "Stats")}
                {tab(Pane::Inspect, "Inspect")}
            </div>
            {move || match dk.pane.get() {
                Pane::Logs => logs().into_any(),
                Pane::Stats => stats().into_any(),
                Pane::Inspect => inspect().into_any(),
            }}
        })
    };

    let resources = move |kind: ResourceKind| {
        let items = move || {
            let Some(r) = dk.resources.get() else {
                return view! { <li class="muted">"Reading\u{2026}"</li> }.into_any();
            };
            let list = kind.of(&r).to_vec();
            if list.is_empty() {
                return view! { <li class="muted">"None."</li> }.into_any();
            }
            list.into_iter()
                .map(|item| {
                    let unused = item.used_by.is_empty();
                    let used = if unused {
                        "unused".to_string()
                    } else {
                        format!("used by {}", item.used_by.join(", "))
                    };
                    let detail = [item.size.as_str(), item.detail.as_str(), used.as_str()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" \u{b7} ");
                    view! {
                        <li class="dk-res" class:unused=unused>
                            <span>{item.name.clone()}</span>
                            <span class="muted small">{detail}</span>
                        </li>
                    }
                })
                .collect_view()
                .into_any()
        };
        view! {
            <div class="dk-res-head">
                <h3>{kind.label()}</h3>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="secondary small"
                    disabled=move || dk.busy.get()
                    on:click=move |_| dk.prune(kind)
                >
                    "Prune unused"
                </button>
            </div>
            {move || dk.note.get().map(|(t, err)| view! {
                <p class=if err { "err small" } else { "muted small" }>{t}</p>
            })}
            <ul class="dk-res-list">{items}</ul>
        }
    };

    let sections = [
        (Section::Containers, "Containers"),
        (Section::Stacks, "Stacks"),
        (Section::Resources(ResourceKind::Images), "Images"),
        (Section::Resources(ResourceKind::Volumes), "Volumes"),
        (Section::Resources(ResourceKind::Networks), "Networks"),
    ];
    let prune_menu = move || {
        dk.prune_menu.get().then(|| {
            view! {
                <div class="menu-backdrop" on:click=move |_| dk.prune_menu.set(false)></div>
                <div class="job-menu dk-prune-menu" role="menu">
                    {[ResourceKind::Images, ResourceKind::Volumes, ResourceKind::Networks]
                        .into_iter()
                        .map(|k| view! {
                            <button type="button" role="menuitem" class="menu-item"
                                on:click=move |_| {
                                    dk.prune_menu.set(false);
                                    dk.prune(k);
                                }>
                                {format!("Unused {}", k.label().to_lowercase())}
                            </button>
                        })
                        .collect_view()}
                </div>
            }
        })
    };

    // Not redrawn by a refresh that finds nothing new.
    let phase = Memo::new(move |_| dk.phase.get());
    view! {
        <div class="tmux-tab svc-tab dk-tab">
            <header class="tmux-head">
                <h2>{format!("Docker on {host_name}")}</h2>
                <Show when=move || dk.sudo.get()>
                    <span class="muted small">"through sudo"</span>
                </Show>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="secondary"
                    disabled=move || phase.get() != Phase::Ready
                    on:click=move |_| dk.reload()
                >
                    "Refresh"
                </button>
            </header>
            {move || match phase.get() {
                Phase::Connecting => view! { <p class="muted">"Connecting\u{2026}"</p> }.into_any(),
                Phase::Closed(why) => view! { <p class="err">{why}</p> }.into_any(),
                Phase::NoDocker => view! { <p class="muted">{NO_DOCKER_TEXT}</p> }.into_any(),
                Phase::Denied => view! {
                    <p class="muted dk-denied">{NO_PERMISSION_TEXT}</p>
                    <button type="button" class="secondary" on:click=move |_| dk.reload()>"Try again"</button>
                }
                .into_any(),
                Phase::Ready => view! {
                    <div class="dk-bar">
                        <div class="seg-bar dk-sections" role="tablist">
                            {sections
                                .into_iter()
                                .map(|(s, label)| view! {
                                    <button
                                        type="button"
                                        class="seg"
                                        role="tab"
                                        class:on=move || dk.section.get() == s
                                        on:click=move |_| dk.set_section(s)
                                    >
                                        {label}
                                    </button>
                                })
                                .collect_view()}
                        </div>
                        <Show when=move || dk.section.get() == Section::Containers>
                            {text_input(dk.search, "Search containers")}
                            <div class="segs dk-filter">
                                {ContainerFilter::ALL
                                    .into_iter()
                                    .map(|f| view! {
                                        <button
                                            type="button"
                                            class="seg"
                                            class:on=move || dk.filter.get() == f
                                            on:click=move |_| dk.filter.set(f)
                                        >
                                            {f.label()}
                                        </button>
                                    })
                                    .collect_view()}
                            </div>
                        </Show>
                        <span class="spacer"></span>
                        <span class="muted small dk-counts">{counts}</span>
                        <span class="dk-prune">
                            <button type="button" class="secondary small" disabled=move || dk.busy.get()
                                aria-haspopup="menu"
                                on:click=move |_| dk.prune_menu.update(|m| *m = !*m)>
                                "Prune\u{2026}"
                            </button>
                            {prune_menu}
                        </span>
                    </div>
                    {move || match dk.section.get() {
                        Section::Containers => view! {
                            <div class="dk-split">
                                <div class="dk-top" on:scroll=move |ev| track_scroll(dk.scroll, ev)>{list}</div>
                                {move || dk.selected.get().is_none().then(|| view! {
                                    {move || dk.note.get().map(|(t, err)| view! {
                                        <p class=if err { "err small" } else { "muted small" }>{t}</p>
                                    })}
                                })}
                                <div class="svc-right dk-dock">{detail}</div>
                            </div>
                        }
                        .into_any(),
                        Section::Stacks => view! {
                            <div class="dk-split">
                                <div class="dk-top">{stacks}</div>
                                {move || dk.note.get().map(|(t, err)| view! {
                                    <p class=if err { "err small" } else { "muted small" }>{t}</p>
                                })}
                            </div>
                        }
                        .into_any(),
                        Section::Resources(kind) => view! {
                            <div class="dk-resources">{resources(kind)}</div>
                        }
                        .into_any(),
                    }}
                }
                .into_any(),
            }}
        </div>
    }
}
