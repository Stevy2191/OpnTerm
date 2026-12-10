// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tool on the phone (#106): a host's containers over a command
//! connection ([`Core::open_tmux`] opens one), grouped by Compose project,
//! filtered and searched; container and project actions; a container's
//! logs, stats and inspect; images, volumes and networks with prune; and
//! Shell ([`Core::connect_command`]). Commands run as the user, or through
//! sudo with the host's sudo password (read here, never handed to the app)
//! when the user may not use Docker. Built and read by
//! `opnterm_core::docker`, as on the desktop and the web. Blocking: call
//! them off the main thread.

use std::sync::Arc;

use opnterm_core::docker::{
    Access, Container, ContainerAction, ContainerFilter, ContainerState, LogLine, NO_DOCKER_STATUS,
    Project, ProjectAction, Resource, ResourceKind, action_command, add_logs, denied, error_text,
    grouped, inspect_command, list_command, logs_command, logs_file_name, parse_containers,
    parse_inspect, parse_logs, parse_resources, parse_stats, project_command, prune_command,
    prune_done, resources_command, shell_command, shown_logs, stats_command,
};

use opnterm_core::run_history::{Again, RunEntry, RunKind};
use opnterm_state::now_ms;

use crate::core::Core;
use crate::error::MobileError;
use crate::session::{Session, SessionListener};

/// A Compose project.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerProject {
    pub name: String,
    pub dir: Option<String>,
    pub files: Vec<String>,
}

impl From<&Project> for DockerProject {
    fn from(p: &Project) -> Self {
        DockerProject {
            name: p.name.clone(),
            dir: p.dir.clone(),
            files: p.files.clone(),
        }
    }
}

impl From<&DockerProject> for Project {
    fn from(p: &DockerProject) -> Self {
        Project {
            name: p.name.clone(),
            dir: p.dir.clone(),
            files: p.files.clone(),
        }
    }
}

/// One container of a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContainerInfo {
    pub id: String,
    pub name: String,
    pub image: String,
    /// Docker's own state word ("running", "exited"), to read it back.
    pub state_word: String,
    /// "running", "healthy", "exited (1)"…
    pub state: String,
    /// "ok", "warn", "err" or "muted", for its dot.
    pub tone: String,
    /// Its processes run (or are paused).
    pub up: bool,
    pub paused: bool,
    /// Unhealthy, restarting, dead or exited with an error.
    pub problem: bool,
    /// `Up 3 hours (healthy)`.
    pub status: String,
    /// `3 hours`.
    pub uptime: String,
    pub ports: String,
    pub project: Option<DockerProject>,
    pub service: Option<String>,
    pub mounts: Vec<String>,
    pub networks: Vec<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

fn state_word(s: &ContainerState) -> String {
    match s {
        ContainerState::Running
        | ContainerState::Healthy
        | ContainerState::Unhealthy
        | ContainerState::Starting => "running".into(),
        ContainerState::Restarting => "restarting".into(),
        ContainerState::Paused => "paused".into(),
        ContainerState::Exited(_) => "exited".into(),
        ContainerState::Created => "created".into(),
        ContainerState::Dead => "dead".into(),
        ContainerState::Other(o) => o.clone(),
    }
}

impl From<&Container> for ContainerInfo {
    fn from(c: &Container) -> Self {
        ContainerInfo {
            id: c.id.clone(),
            name: c.name.clone(),
            image: c.image.clone(),
            state_word: state_word(&c.state),
            state: c.state.label(),
            tone: c.state.tone().to_string(),
            up: c.state.up(),
            paused: c.state == ContainerState::Paused,
            problem: c.state.problem(),
            status: c.status.clone(),
            uptime: c.uptime(),
            ports: c.ports.clone(),
            project: c.project.as_ref().map(DockerProject::from),
            service: c.service.clone(),
            mounts: c.mounts.clone(),
            networks: c.networks.clone(),
            cpu: c.cpu.clone(),
            memory: c.memory.clone(),
        }
    }
}

impl From<&ContainerInfo> for Container {
    fn from(c: &ContainerInfo) -> Self {
        Container {
            id: c.id.clone(),
            name: c.name.clone(),
            image: c.image.clone(),
            state: ContainerState::read(&c.state_word, &c.status),
            status: c.status.clone(),
            ports: c.ports.clone(),
            project: c.project.as_ref().map(Project::from),
            service: c.service.clone(),
            mounts: c.mounts.clone(),
            networks: c.networks.clone(),
            cpu: c.cpu.clone(),
            memory: c.memory.clone(),
        }
    }
}

/// What the host's Docker shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DockerListing {
    /// No `docker` command on the host.
    NoDocker,
    /// The user may not use Docker, and no sudo password is saved.
    Denied,
    Containers {
        list: Vec<ContainerInfo>,
        /// It ran through sudo: pass `sudo` true to the next calls.
        sudo: bool,
    },
}

/// Containers of one Compose project (or of none).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerGroup {
    pub project: Option<DockerProject>,
    pub containers: Vec<ContainerInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DockerFilter {
    All,
    Running,
    Stopped,
    Problems,
}

impl From<DockerFilter> for ContainerFilter {
    fn from(f: DockerFilter) -> Self {
        match f {
            DockerFilter::All => ContainerFilter::All,
            DockerFilter::Running => ContainerFilter::Running,
            DockerFilter::Stopped => ContainerFilter::Stopped,
            DockerFilter::Problems => ContainerFilter::Problems,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DockerAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Remove,
}

impl From<DockerAction> for ContainerAction {
    fn from(a: DockerAction) -> Self {
        match a {
            DockerAction::Start => ContainerAction::Start,
            DockerAction::Stop => ContainerAction::Stop,
            DockerAction::Restart => ContainerAction::Restart,
            DockerAction::Pause => ContainerAction::Pause,
            DockerAction::Unpause => ContainerAction::Unpause,
            DockerAction::Remove => ContainerAction::Remove,
        }
    }
}

impl From<ContainerAction> for DockerAction {
    fn from(a: ContainerAction) -> Self {
        match a {
            ContainerAction::Start => DockerAction::Start,
            ContainerAction::Stop => DockerAction::Stop,
            ContainerAction::Restart => DockerAction::Restart,
            ContainerAction::Pause => DockerAction::Pause,
            ContainerAction::Unpause => DockerAction::Unpause,
            ContainerAction::Remove => DockerAction::Remove,
        }
    }
}

const ACTIONS: [DockerAction; 6] = [
    DockerAction::Start,
    DockerAction::Stop,
    DockerAction::Restart,
    DockerAction::Pause,
    DockerAction::Unpause,
    DockerAction::Remove,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DockerProjectAction {
    Up,
    Down,
    Restart,
    Pull,
}

impl From<DockerProjectAction> for ProjectAction {
    fn from(a: DockerProjectAction) -> Self {
        match a {
            DockerProjectAction::Up => ProjectAction::Up,
            DockerProjectAction::Down => ProjectAction::Down,
            DockerProjectAction::Restart => ProjectAction::Restart,
            DockerProjectAction::Pull => ProjectAction::Pull,
        }
    }
}

impl From<ProjectAction> for DockerProjectAction {
    fn from(a: ProjectAction) -> Self {
        match a {
            ProjectAction::Up => DockerProjectAction::Up,
            ProjectAction::Down => DockerProjectAction::Down,
            ProjectAction::Restart => DockerProjectAction::Restart,
            ProjectAction::Pull => DockerProjectAction::Pull,
        }
    }
}

const PROJECT_ACTIONS: [DockerProjectAction; 4] = [
    DockerProjectAction::Up,
    DockerProjectAction::Down,
    DockerProjectAction::Restart,
    DockerProjectAction::Pull,
];

/// One action button for a container.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerActionChoice {
    pub action: DockerAction,
    pub label: String,
    pub fits: bool,
    /// Asked first (Remove): the question and what happens.
    pub confirm_title: Option<String>,
    pub confirm_body: Option<String>,
}

/// One action button for a Compose project.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerProjectChoice {
    pub action: DockerProjectAction,
    pub label: String,
    /// Asked first (Down).
    pub confirm_title: Option<String>,
    pub confirm_body: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DockerResourceKind {
    Images,
    Volumes,
    Networks,
}

impl From<DockerResourceKind> for ResourceKind {
    fn from(k: DockerResourceKind) -> Self {
        match k {
            DockerResourceKind::Images => ResourceKind::Images,
            DockerResourceKind::Volumes => ResourceKind::Volumes,
            DockerResourceKind::Networks => ResourceKind::Networks,
        }
    }
}

impl From<ResourceKind> for DockerResourceKind {
    fn from(k: ResourceKind) -> Self {
        match k {
            ResourceKind::Images => DockerResourceKind::Images,
            ResourceKind::Volumes => DockerResourceKind::Volumes,
            ResourceKind::Networks => DockerResourceKind::Networks,
        }
    }
}

/// A label and a value.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerRow {
    pub label: String,
    pub value: String,
}

fn rows<K: ToString>(list: Vec<(K, String)>) -> Vec<DockerRow> {
    list.into_iter()
        .map(|(k, v)| DockerRow {
            label: k.to_string(),
            value: v,
        })
        .collect()
}

/// A log line: Docker's timestamp and the text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerLogLine {
    pub time: String,
    pub text: String,
}

fn to_lines(l: Vec<DockerLogLine>) -> Vec<LogLine> {
    l.into_iter()
        .map(|l| LogLine {
            time: l.time,
            text: l.text,
        })
        .collect()
}

fn from_lines(l: Vec<LogLine>) -> Vec<DockerLogLine> {
    l.into_iter()
        .map(|l| DockerLogLine {
            time: l.time,
            text: l.text,
        })
        .collect()
}

/// A container's inspect.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerInspect {
    /// Image, command, created, started, restart policy, restarts.
    pub facts: Vec<DockerRow>,
    /// Environment (show values only when tapped).
    pub env: Vec<DockerRow>,
    pub mounts: Vec<String>,
    pub networks: Vec<String>,
    pub labels: Vec<DockerRow>,
}

/// An image, volume or network.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerResource {
    pub name: String,
    pub size: String,
    pub detail: String,
    /// The containers that use it; none: unused.
    pub used_by: Vec<String>,
}

impl From<&Resource> for DockerResource {
    fn from(r: &Resource) -> Self {
        DockerResource {
            name: r.name.clone(),
            size: r.size.clone(),
            detail: r.detail.clone(),
            used_by: r.used_by.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerResources {
    pub images: Vec<DockerResource>,
    pub volumes: Vec<DockerResource>,
    pub networks: Vec<DockerResource>,
}

/// The question asked before a prune.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DockerQuestion {
    pub title: String,
    pub body: String,
}

/// The containers to show, grouped by project (projects first by name).
#[uniffi::export]
pub fn docker_grouped(
    all: Vec<ContainerInfo>,
    filter: DockerFilter,
    search: String,
) -> Vec<DockerGroup> {
    let list: Vec<Container> = all.iter().map(Container::from).collect();
    grouped(&list, filter.into(), &search)
        .into_iter()
        .map(|(p, cs)| DockerGroup {
            project: p.map(DockerProject::from),
            containers: cs.into_iter().map(ContainerInfo::from).collect(),
        })
        .collect()
}

/// The action buttons for `container`.
#[uniffi::export]
pub fn docker_actions(container: ContainerInfo) -> Vec<DockerActionChoice> {
    let c = Container::from(&container);
    ACTIONS
        .into_iter()
        .map(|a| {
            let action: ContainerAction = a.into();
            let (confirm_title, confirm_body) = action.confirm(&c).unzip();
            DockerActionChoice {
                action: a,
                label: action.label().to_string(),
                fits: action.fits(&c),
                confirm_title,
                confirm_body,
            }
        })
        .collect()
}

/// The action buttons for `project`.
#[uniffi::export]
pub fn docker_project_actions(project: DockerProject) -> Vec<DockerProjectChoice> {
    let p = Project::from(&project);
    PROJECT_ACTIONS
        .into_iter()
        .map(|a| {
            let action: ProjectAction = a.into();
            let (confirm_title, confirm_body) = action.confirm(&p).unzip();
            DockerProjectChoice {
                action: a,
                label: action.label().to_string(),
                confirm_title,
                confirm_body,
            }
        })
        .collect()
}

/// `kept` with `new` lines added (those after the last one kept), at most
/// `max` lines.
#[uniffi::export]
pub fn docker_logs_add(
    kept: Vec<DockerLogLine>,
    new: Vec<DockerLogLine>,
    max: u32,
) -> Vec<DockerLogLine> {
    let mut k = to_lines(kept);
    add_logs(&mut k, to_lines(new), max as usize);
    from_lines(k)
}

/// The lines to show: those containing `search` (any case), with their
/// timestamps when `timestamps`.
#[uniffi::export]
pub fn docker_logs_shown(
    lines: Vec<DockerLogLine>,
    search: String,
    timestamps: bool,
) -> Vec<String> {
    shown_logs(&to_lines(lines), &search, timestamps)
}

/// A file name for `container`'s log.
#[uniffi::export]
pub fn docker_logs_file_name(container: String) -> String {
    logs_file_name(&container)
}

/// What to ask before pruning `kind`.
#[uniffi::export]
pub fn docker_prune_question(kind: DockerResourceKind) -> DockerQuestion {
    let (title, body) = ResourceKind::from(kind).prune_question();
    DockerQuestion { title, body }
}

#[uniffi::export]
impl Core {
    /// The containers of `session`'s host (`host_id`); `sudo`: through the
    /// host's sudo password (what the last listing said). Switches to sudo
    /// by itself when the user may not use Docker and a password is saved.
    pub fn docker_list(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
    ) -> Result<DockerListing, MobileError> {
        let (out, status, sudo) =
            self.docker_run(&session, &host_id, sudo, |a| Some(list_command(a)))?;
        if status == Some(NO_DOCKER_STATUS) {
            return Ok(DockerListing::NoDocker);
        }
        let list = parse_containers(&out);
        if list.is_empty() && denied(&out) {
            return Ok(DockerListing::Denied);
        }
        Ok(DockerListing::Containers {
            list: list.iter().map(ContainerInfo::from).collect(),
            sudo,
        })
    }

    /// Does `action` to `container`; returns what to say.
    pub fn docker_action(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        container: ContainerInfo,
        action: DockerAction,
    ) -> Result<String, MobileError> {
        self.container_act(
            &session,
            &host_id,
            sudo,
            Container::from(&container),
            action.into(),
        )
    }

    /// Does `action` to Compose project `project`; returns what to say.
    pub fn docker_project_action(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        project: DockerProject,
        action: DockerProjectAction,
    ) -> Result<String, MobileError> {
        self.project_act(
            &session,
            &host_id,
            sudo,
            Project::from(&project),
            action.into(),
        )
    }
}

impl Core {
    /// Does `action` to `c`, kept in the run history; returns what to say.
    pub(crate) fn container_act(
        &self,
        session: &Session,
        host_id: &str,
        sudo: bool,
        c: Container,
        action: ContainerAction,
    ) -> Result<String, MobileError> {
        let host_id = host_id.to_string();
        let entry = self.run_action(
            RunKind::Docker,
            &format!("{} {}", action.label(), c.name),
            &host_id,
            Some(Again::Container {
                name: c.name.clone(),
                action,
            }),
        );
        let r = self.docker_run(session, &host_id, sudo, |a| {
            action_command(action, &c.id, a)
        });
        let r = self.log_docker(entry, r)?;
        done(r, || action.done_text(&c))
    }

    /// Does `action` to Compose project `p`, kept in the run history;
    /// returns what to say.
    pub(crate) fn project_act(
        &self,
        session: &Session,
        host_id: &str,
        sudo: bool,
        p: Project,
        action: ProjectAction,
    ) -> Result<String, MobileError> {
        let host_id = host_id.to_string();
        let entry = self.run_action(
            RunKind::Docker,
            &format!("{} {}", action.label(), p.name),
            &host_id,
            Some(Again::Project {
                name: p.name.clone(),
                action,
            }),
        );
        let r = self.docker_run(session, &host_id, sudo, |a| project_command(action, &p, a));
        let r = self.log_docker(entry, r)?;
        done(r, || action.done_text(&p))
    }

    /// Removes the unused ones of `kind`, kept in the run history; returns
    /// what to say.
    pub(crate) fn prune_act(
        &self,
        session: &Session,
        host_id: &str,
        sudo: bool,
        kind: ResourceKind,
    ) -> Result<String, MobileError> {
        let entry = self.run_action(
            RunKind::Docker,
            &format!("Remove unused {}", kind.label().to_lowercase()),
            host_id,
            Some(Again::Prune { kind }),
        );
        let r = self.docker_run(session, host_id, sudo, |a| Some(prune_command(kind, a)));
        let r = self.log_docker(entry, r)?;
        let out = r.0.clone();
        done(r, || prune_done(kind, &out))
    }

    /// The containers of `session`'s host, for Run again (#108): sudo when
    /// the user may not use Docker and a password is saved.
    pub(crate) fn containers_now(
        &self,
        session: &Session,
        host_id: &str,
    ) -> Result<(Vec<Container>, bool), MobileError> {
        let (out, status, sudo) =
            self.docker_run(session, host_id, false, |a| Some(list_command(a)))?;
        if status == Some(NO_DOCKER_STATUS) {
            return Err(MobileError::Invalid("Docker is not on this host.".into()));
        }
        Ok((parse_containers(&out), sudo))
    }
}

#[uniffi::export]
impl Core {
    /// `container`'s log: the last `lines`, or those since `since` (a
    /// line's time, when following).
    pub fn docker_logs(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        container: String,
        lines: u32,
        since: Option<String>,
    ) -> Result<Vec<DockerLogLine>, MobileError> {
        let (out, status, _) = self.docker_run(&session, &host_id, sudo, |a| {
            logs_command(&container, lines, since.as_deref(), a)
        })?;
        match status {
            Some(0) | None => Ok(from_lines(parse_logs(&out))),
            _ => Err(MobileError::Invalid(error_text(&out, status))),
        }
    }

    /// `container`'s use now: CPU, memory, network, block I/O, processes.
    pub fn docker_stats(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        container: String,
    ) -> Result<Vec<DockerRow>, MobileError> {
        let (out, status, _) =
            self.docker_run(&session, &host_id, sudo, |a| stats_command(&container, a))?;
        let s = parse_stats(&out).ok_or_else(|| MobileError::Invalid(error_text(&out, status)))?;
        Ok(rows(s.rows()))
    }

    pub fn docker_inspect(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        container: String,
    ) -> Result<DockerInspect, MobileError> {
        let (out, status, _) =
            self.docker_run(&session, &host_id, sudo, |a| inspect_command(&container, a))?;
        let i =
            parse_inspect(&out).ok_or_else(|| MobileError::Invalid(error_text(&out, status)))?;
        Ok(DockerInspect {
            facts: rows(vec![
                ("Image", i.image),
                ("Command", i.command),
                ("Created", i.created),
                ("Started", i.started),
                ("Restart policy", i.restart_policy),
                ("Restarts", i.restarts.to_string()),
            ]),
            env: rows(i.env),
            mounts: i.mounts,
            networks: i.networks,
            labels: rows(i.labels),
        })
    }

    /// Images, volumes and networks, with what of `containers` uses each.
    pub fn docker_resources(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        containers: Vec<ContainerInfo>,
    ) -> Result<DockerResources, MobileError> {
        let (out, _, _) =
            self.docker_run(&session, &host_id, sudo, |a| Some(resources_command(a)))?;
        let list: Vec<Container> = containers.iter().map(Container::from).collect();
        let r = parse_resources(&out, &list);
        let all = |l: &[Resource]| l.iter().map(DockerResource::from).collect();
        Ok(DockerResources {
            images: all(&r.images),
            volumes: all(&r.volumes),
            networks: all(&r.networks),
        })
    }

    /// Removes the unused ones of `kind`; returns what to say.
    pub fn docker_prune(
        &self,
        session: Arc<Session>,
        host_id: String,
        sudo: bool,
        kind: DockerResourceKind,
    ) -> Result<String, MobileError> {
        self.prune_act(&session, &host_id, sudo, kind.into())
    }

    /// A terminal on `host_id` running a shell in `container` (`sudo`:
    /// through sudo, which asks for the password in the terminal). SSH
    /// only.
    #[allow(clippy::too_many_arguments)]
    pub fn connect_container_shell(
        self: Arc<Self>,
        host_id: String,
        container: String,
        sudo: bool,
        cols: u16,
        rows: u16,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, MobileError> {
        let command = shell_command(&container, sudo)
            .ok_or_else(|| MobileError::Invalid(format!("{container} is not a container name")))?;
        self.connect_command(host_id, command, cols, rows, listener)
    }
}

impl Core {
    /// Keeps a Docker change in the run history (#108); passes `r` on.
    fn log_docker(
        &self,
        entry: Option<RunEntry>,
        r: Result<Ran, MobileError>,
    ) -> Result<Ran, MobileError> {
        if let Some(mut e) = entry {
            let kept = match &r {
                Ok((out, status, _)) => Ok((out.clone(), *status)),
                Err(err) => Err(err.to_string()),
            };
            e.action_result(&kept, now_ms());
            self.log_run(e);
        }
        r
    }

    /// Runs the command `make` builds; when the user may not use Docker and
    /// a sudo password is saved, through sudo. Returns whether sudo ran it.
    fn docker_run(
        &self,
        session: &Session,
        host_id: &str,
        sudo: bool,
        make: impl Fn(&Access) -> Option<String>,
    ) -> Result<Ran, MobileError> {
        let password = self
            .host_about(host_id)?
            .sudo_password
            .map(|p| p.expose().to_string());
        let access = |sudo: bool| match password.as_deref().filter(|_| sudo) {
            Some(p) => Access::sudo(p),
            None => Access::user(),
        };
        let bad = || MobileError::Invalid("That is not a name OpnTerm runs commands on".into());
        let sudo = sudo && password.is_some();
        let (out, status) = session.exec(&make(&access(sudo)).ok_or_else(bad)?)?;
        if sudo || password.is_none() || status == Some(0) || !denied(&out) {
            return Ok((out, status, sudo));
        }
        let (out, status) = session.exec(&make(&access(true)).ok_or_else(bad)?)?;
        Ok((out, status, true))
    }
}

/// A command's output, exit status, and whether sudo ran it.
type Ran = (String, Option<u32>, bool);

fn done((out, status, _): Ran, text: impl FnOnce() -> String) -> Result<String, MobileError> {
    match status {
        Some(0) | None => Ok(text()),
        _ => Err(MobileError::Invalid(error_text(&out, status))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, state: &str, status: &str, project: Option<&str>) -> ContainerInfo {
        ContainerInfo::from(&Container {
            id: format!("{name}-id"),
            name: name.into(),
            image: "nginx".into(),
            state: ContainerState::read(state, status),
            status: status.into(),
            ports: String::new(),
            project: project.map(|p| Project {
                name: p.into(),
                dir: Some("/srv".into()),
                files: vec!["/srv/compose.yml".into()],
            }),
            service: project.map(|_| "web".into()),
            mounts: vec![],
            networks: vec![],
            cpu: None,
            memory: None,
        })
    }

    #[test]
    fn round_trip_group_and_actions() {
        let all = vec![
            info("web", "running", "Up 3 hours (unhealthy)", Some("shop")),
            info("db", "exited", "Exited (1) 2 days ago", Some("shop")),
            info("lone", "paused", "Up 1 hour (Paused)", None),
        ];
        // The state reads back from the record.
        for c in &all {
            assert_eq!(ContainerInfo::from(&Container::from(c)), *c);
        }
        assert_eq!(all[0].state, "unhealthy");
        assert!(all[0].problem && all[1].problem && all[2].paused);
        let groups = docker_grouped(all.clone(), DockerFilter::All, String::new());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].project.as_ref().unwrap().name, "shop");
        assert_eq!(groups[0].containers.len(), 2);
        let problems = docker_grouped(all.clone(), DockerFilter::Problems, String::new());
        assert_eq!(
            problems.iter().map(|g| g.containers.len()).sum::<usize>(),
            2
        );

        let acts = docker_actions(all[2].clone());
        let fits = |a| acts.iter().find(|c| c.action == a).unwrap().fits;
        assert!(fits(DockerAction::Unpause) && !fits(DockerAction::Pause));
        let rm = acts
            .iter()
            .find(|c| c.action == DockerAction::Remove)
            .unwrap();
        assert!(rm.confirm_title.is_some());
        let down = docker_project_actions(all[0].project.clone().unwrap())
            .into_iter()
            .find(|c| c.action == DockerProjectAction::Down)
            .unwrap();
        assert!(down.confirm_title.is_some());

        let line = |t: &str, x: &str| DockerLogLine {
            time: t.into(),
            text: x.into(),
        };
        let kept = docker_logs_add(
            vec![line("2026-12-08T10:00:00Z", "a")],
            vec![
                line("2026-12-08T10:00:00Z", "a"),
                line("2026-12-08T10:00:01Z", "b"),
            ],
            100,
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(docker_logs_shown(kept, "B".into(), false), ["b"]);
        assert!(
            !docker_prune_question(DockerResourceKind::Images)
                .title
                .is_empty()
        );
    }
}
