// SPDX-License-Identifier: GPL-3.0-or-later
//! The Services tool on the phone (#107): a host's systemd services over a
//! command connection ([`Core::open_tmux`] opens one), filtered, searched
//! and pinned; Start, Stop, Restart, Reload, Enable and Disable as root
//! through the host's sudo password (read here, never handed to the app);
//! a service's status, journal and unit file. Built and read by
//! `opnterm_core::services`, as on the desktop and the web. Blocking: call
//! them off the main thread.

use std::sync::Arc;

use opnterm_core::services::{
    LogQuery, NO_SYSTEMD_STATUS, Service, ServiceAction, ServiceFilter, ServiceState,
    action_command, action_error, detail_command, detail_rows, logs_command, parse_detail,
    parse_logs, parse_services, search_logs, shown_services, toggle_pin, unit_file_command,
};

use opnterm_core::run_history::{Again, RunKind};
use opnterm_state::now_ms;

use crate::core::{Core, parse_id};
use crate::error::MobileError;
use crate::session::Session;

/// One service of a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServiceInfo {
    /// `nginx.service`, for actions.
    pub unit: String,
    /// `nginx`.
    pub name: String,
    pub description: String,
    /// "running", "failed", "inactive"…
    pub state: String,
    pub running: bool,
    pub failed: bool,
    /// Its boot setting ("enabled", "disabled", "static"…), if known.
    pub boot: Option<String>,
    /// Starts at boot.
    pub enabled: bool,
}

impl From<&Service> for ServiceInfo {
    fn from(s: &Service) -> Self {
        ServiceInfo {
            unit: s.unit.clone(),
            name: s.name().to_string(),
            description: s.description.clone(),
            state: s.state.label().to_string(),
            running: s.state == ServiceState::Running,
            failed: s.state == ServiceState::Failed,
            boot: s.boot.clone(),
            enabled: s.enabled(),
        }
    }
}

impl From<&ServiceInfo> for Service {
    fn from(s: &ServiceInfo) -> Self {
        Service {
            unit: s.unit.clone(),
            description: s.description.clone(),
            state: match s.state.as_str() {
                "running" => ServiceState::Running,
                "exited" => ServiceState::Exited,
                "failed" => ServiceState::Failed,
                "inactive" => ServiceState::Inactive,
                other => ServiceState::Other(other.to_string()),
            },
            boot: s.boot.clone(),
        }
    }
}

/// What the host's systemd shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ServicesListing {
    /// The host does not use systemd.
    NoSystemd,
    Services {
        list: Vec<ServiceInfo>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServicesFilter {
    All,
    Running,
    Failed,
    Enabled,
}

impl From<ServicesFilter> for ServiceFilter {
    fn from(f: ServicesFilter) -> Self {
        match f {
            ServicesFilter::All => ServiceFilter::All,
            ServicesFilter::Running => ServiceFilter::Running,
            ServicesFilter::Failed => ServiceFilter::Failed,
            ServicesFilter::Enabled => ServiceFilter::Enabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServiceActionKind {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl From<ServiceActionKind> for ServiceAction {
    fn from(a: ServiceActionKind) -> Self {
        match a {
            ServiceActionKind::Start => ServiceAction::Start,
            ServiceActionKind::Stop => ServiceAction::Stop,
            ServiceActionKind::Restart => ServiceAction::Restart,
            ServiceActionKind::Reload => ServiceAction::Reload,
            ServiceActionKind::Enable => ServiceAction::Enable,
            ServiceActionKind::Disable => ServiceAction::Disable,
        }
    }
}

impl From<ServiceAction> for ServiceActionKind {
    fn from(a: ServiceAction) -> Self {
        match a {
            ServiceAction::Start => ServiceActionKind::Start,
            ServiceAction::Stop => ServiceActionKind::Stop,
            ServiceAction::Restart => ServiceActionKind::Restart,
            ServiceAction::Reload => ServiceActionKind::Reload,
            ServiceAction::Enable => ServiceActionKind::Enable,
            ServiceAction::Disable => ServiceActionKind::Disable,
        }
    }
}

const ACTIONS: [ServiceActionKind; 6] = [
    ServiceActionKind::Start,
    ServiceActionKind::Stop,
    ServiceActionKind::Restart,
    ServiceActionKind::Reload,
    ServiceActionKind::Enable,
    ServiceActionKind::Disable,
];

/// One action button for a service.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServiceActionChoice {
    pub action: ServiceActionKind,
    pub label: String,
    /// It makes sense now (Start for a stopped service…).
    pub fits: bool,
    /// Asked first (Stop and Disable): the question and what happens.
    pub confirm_title: Option<String>,
    pub confirm_body: Option<String>,
}

/// One row of a service's status ("Main PID", "1234").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServiceDetailRow {
    pub label: String,
    pub value: String,
}

/// Journal lines of a service.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServiceLogs {
    pub lines: Vec<String>,
    /// Where to continue from when following.
    pub cursor: Option<String>,
    /// The user does not see the whole system journal: asking again with
    /// `as_root` (the host's sudo password) shows every line.
    pub partial: bool,
}

/// The services to show, in order: pinned first, then failed, then by name.
#[uniffi::export]
pub fn services_shown(
    all: Vec<ServiceInfo>,
    filter: ServicesFilter,
    search: String,
    pinned: Vec<String>,
) -> Vec<ServiceInfo> {
    let list: Vec<Service> = all.iter().map(Service::from).collect();
    shown_services(&list, filter.into(), &search, &pinned)
        .into_iter()
        .map(ServiceInfo::from)
        .collect()
}

/// The action buttons for `service`.
#[uniffi::export]
pub fn service_actions(service: ServiceInfo) -> Vec<ServiceActionChoice> {
    let s = Service::from(&service);
    ACTIONS
        .into_iter()
        .map(|a| {
            let action: ServiceAction = a.into();
            let (confirm_title, confirm_body) = action.confirm(&s).unzip();
            ServiceActionChoice {
                action: a,
                label: action.label().to_string(),
                fits: action.fits(&s),
                confirm_title,
                confirm_body,
            }
        })
        .collect()
}

/// The lines of `lines` that contain `search` (any case).
#[uniffi::export]
pub fn service_log_search(lines: Vec<String>, search: String) -> Vec<String> {
    search_logs(&lines, &search).into_iter().cloned().collect()
}

#[uniffi::export]
impl Session {
    pub fn services_list(&self) -> Result<ServicesListing, MobileError> {
        let (text, status) = self.exec(&opnterm_core::services::list_command())?;
        if status == Some(NO_SYSTEMD_STATUS) {
            return Ok(ServicesListing::NoSystemd);
        }
        Ok(ServicesListing::Services {
            list: parse_services(&text)
                .iter()
                .map(ServiceInfo::from)
                .collect(),
        })
    }

    pub fn service_detail(&self, unit: String) -> Result<Vec<ServiceDetailRow>, MobileError> {
        let cmd = detail_command(&unit).ok_or_else(|| bad_unit(&unit))?;
        let (text, _) = self.exec(&cmd)?;
        Ok(detail_rows(&parse_detail(&text))
            .into_iter()
            .map(|(label, value)| ServiceDetailRow {
                label: label.to_string(),
                value,
            })
            .collect())
    }

    pub fn service_unit_file(&self, unit: String) -> Result<String, MobileError> {
        let cmd = unit_file_command(&unit).ok_or_else(|| bad_unit(&unit))?;
        Ok(self.exec(&cmd)?.0)
    }
}

fn bad_unit(unit: &str) -> MobileError {
    MobileError::Invalid(format!(
        "{unit} is not a service name OpnTerm runs commands on"
    ))
}

#[uniffi::export]
impl Core {
    /// The services pinned to the top for host `host_id`.
    pub fn pinned_services(&self, host_id: String) -> Result<Vec<String>, MobileError> {
        Ok(self.host_about(&host_id)?.pinned_services)
    }

    /// Pins `unit` for host `host_id`, or unpins it; returns the pins.
    pub fn toggle_service_pin(
        &self,
        host_id: String,
        unit: String,
    ) -> Result<Vec<String>, MobileError> {
        let uuid = parse_id(&host_id)?;
        let mut data = self.data();
        let ws = Self::host_workspace(&data, uuid)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let mut h = snap
            .hosts
            .iter()
            .find(|h| h.id.0 == uuid)
            .cloned()
            .ok_or_else(|| MobileError::Invalid("That host is gone".into()))?;
        let pins = toggle_pin(&h.settings.about.pinned_services, &unit);
        h.settings.about.pinned_services = pins.clone();
        data.save_host(&h)?;
        Ok(pins)
    }

    /// Does `action` to `unit` on `session`'s host (`host_id`), as root
    /// through the host's sudo password when one is saved; returns what to
    /// say ("Restarted nginx.").
    pub fn service_action(
        &self,
        session: Arc<Session>,
        host_id: String,
        service: ServiceInfo,
        action: ServiceActionKind,
    ) -> Result<String, MobileError> {
        self.service_act(&session, &host_id, &Service::from(&service), action.into())
    }
}

impl Core {
    /// Does `action` to service `s` on `session`'s host, kept in the run
    /// history; returns what to say.
    pub(crate) fn service_act(
        &self,
        session: &Session,
        host_id: &str,
        s: &Service,
        action: ServiceAction,
    ) -> Result<String, MobileError> {
        let password = self.host_about(host_id)?.sudo_password;
        let cmd = action_command(action, &s.unit, password.as_ref().map(|p| p.expose()))
            .ok_or_else(|| bad_unit(&s.unit))?;
        let entry = self.run_action(
            RunKind::Service,
            &format!("{} {}", action.label(), s.name()),
            host_id,
            Some(Again::Service {
                unit: s.unit.clone(),
                action,
            }),
        );
        let r = session.exec(&cmd);
        if let Some(mut e) = entry {
            let kept = match &r {
                Ok(ran) => Ok(ran.clone()),
                Err(err) => Err(err.to_string()),
            };
            e.action_result(&kept, now_ms());
            self.log_run(e);
        }
        match r? {
            (_, Some(0) | None) => Ok(action.done_text(s)),
            (text, status) => Err(MobileError::Invalid(action_error(&text, status))),
        }
    }
}

#[uniffi::export]
impl Core {
    /// `unit`'s journal on `session`'s host: the last `lines` (or those
    /// after `after`, when following), between `since` and `until` (blank:
    /// any); `as_root`: through the host's sudo password.
    #[allow(clippy::too_many_arguments)]
    pub fn service_logs(
        &self,
        session: Arc<Session>,
        host_id: String,
        unit: String,
        lines: u32,
        since: String,
        until: String,
        after: Option<String>,
        as_root: bool,
    ) -> Result<ServiceLogs, MobileError> {
        let password = if as_root {
            self.host_about(&host_id)?
                .sudo_password
                .map(|p| p.expose().to_string())
        } else {
            None
        };
        let blank = |t: String| Some(t.trim().to_string()).filter(|t| !t.is_empty());
        let q = LogQuery {
            lines,
            since: blank(since),
            until: blank(until),
            after,
            password,
        };
        let cmd = logs_command(&unit, &q).ok_or_else(|| {
            MobileError::Invalid(
                "That time is not one journalctl reads: try 2026-12-08 10:00, -1h or today.".into(),
            )
        })?;
        let logs = parse_logs(&session.exec(&cmd)?.0);
        Ok(ServiceLogs {
            lines: logs.lines,
            cursor: logs.cursor,
            partial: logs.partial,
        })
    }
}

impl Core {
    pub(crate) fn host_about(
        &self,
        host_id: &str,
    ) -> Result<opnterm_core::about::HostAbout, MobileError> {
        let uuid = parse_id(host_id)?;
        let data = self.data();
        let ws = Self::host_workspace(&data, uuid)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        // The sudo password is the host's own, else its folder's.
        snap.hosts
            .iter()
            .find(|h| h.id.0 == uuid)
            .map(|h| {
                let mut about = h.settings.about.clone();
                about.sudo_password = opnterm_core::inherit::sudo_password_in(h, &snap.folders);
                about
            })
            .ok_or_else(|| MobileError::Invalid("That host is gone".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(unit: &str, state: &str, boot: &str) -> ServiceInfo {
        ServiceInfo::from(&Service::from(&ServiceInfo {
            unit: unit.into(),
            name: String::new(),
            description: String::new(),
            state: state.into(),
            running: false,
            failed: false,
            boot: Some(boot.into()),
            enabled: false,
        }))
    }

    #[test]
    fn shown_and_actions() {
        let all = vec![
            info("web.service", "running", "enabled"),
            info("backup.service", "failed", "enabled"),
            info("idle.service", "inactive", "disabled"),
        ];
        let names = |l: Vec<ServiceInfo>| l.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(
            names(services_shown(
                all.clone(),
                ServicesFilter::All,
                String::new(),
                vec![]
            )),
            ["backup", "idle", "web"]
        );
        assert_eq!(
            names(services_shown(
                all.clone(),
                ServicesFilter::Enabled,
                String::new(),
                vec!["web.service".into()]
            )),
            ["web", "backup"]
        );
        assert!(all[0].running && all[1].failed && all[0].enabled && !all[2].enabled);
        let acts = service_actions(all[0].clone());
        let stop = acts
            .iter()
            .find(|a| a.action == ServiceActionKind::Stop)
            .unwrap();
        assert!(stop.fits);
        assert_eq!(stop.confirm_title.as_deref(), Some("Stop web?"));
        let start = acts
            .iter()
            .find(|a| a.action == ServiceActionKind::Start)
            .unwrap();
        assert!(!start.fits && start.confirm_title.is_none());
        assert_eq!(
            service_log_search(vec!["a Started".into(), "b".into()], "started".into()),
            ["a Started"]
        );
    }
}
