// SPDX-License-Identifier: GPL-3.0-or-later
//! Tunnels on the phone (#109): a host's saved port forwards running on an
//! SSH connection of their own, with no terminal, as the desktop's tunnels
//! (`opnterm_connect::tunnel`: it signs in, starts the forwards and signs
//! in again when the connection drops). Start, Stop and Restart; each
//! tunnel's state and its forwards' in the desktop's words
//! (`opnterm_state::tunnels`, `opnterm_state::forwards`).
//!
//! The phone asks nothing while a tunnel signs in: the host's password or
//! key must be saved and its host key trusted (connect once first).
//! Forwards that need approval (remote ones, and ones open to other
//! devices) start only when the user confirmed them for this start
//! ([`Core::tunnel_approvals`] lists them). Each run is one entry in the
//! run history (#108), Running until it stops.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use futures::future::BoxFuture;
use opnterm_connect::{CredentialPrompter, Fetched, Target, TargetSource, TunnelHandle};
use opnterm_core::forward::{ForwardStatus, PortForward, TunnelPhase, TunnelReport};
use opnterm_core::ids::HostId;
use opnterm_core::model::{Host, Protocol};
use opnterm_core::run_history::{Again, RunEntry, RunKind};
use opnterm_core::secret::Secret;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_state::forwards::forward_row;
use opnterm_state::now_ms;
use opnterm_state::tunnels::phase_text;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

/// One tunnel the phone started.
pub(crate) struct PhoneTunnel {
    name: String,
    handle: TunnelHandle,
    /// The user confirmed the forwards that need approval.
    approved: bool,
    /// Its run history entry, until it stops.
    entry: Option<RunEntry>,
}

/// The phone's tunnels, by host id.
pub(crate) type Tunnels = HashMap<String, PhoneTunnel>;

/// One forward of a tunnel.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TunnelForwardRow {
    /// "Local 5433 -> db.internal:5432".
    pub title: String,
    /// "Listening on 127.0.0.1:5433 · 2 connections", "Stopped".
    pub detail: String,
    /// Why it failed, or its last connection problem.
    pub problem: Option<String>,
    pub failed: bool,
}

/// A host's tunnel: running, or its saved forwards when it is not.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TunnelInfo {
    pub host_id: String,
    pub host: String,
    /// Connecting, connected or waiting to reconnect.
    pub running: bool,
    /// "Connected", "Not connected: ... Trying again in 5 s.", "Stopped".
    pub phase: String,
    /// It stopped for a reason, or is not connected.
    pub problem: bool,
    pub forwards: Vec<TunnelForwardRow>,
}

fn rows(forwards: &[ForwardStatus]) -> Vec<TunnelForwardRow> {
    forwards
        .iter()
        .map(|s| {
            let r = forward_row(s);
            TunnelForwardRow {
                title: r.title,
                detail: r.detail,
                problem: r.problem,
                failed: r.failed,
            }
        })
        .collect()
}

fn tunnel_info(host_id: &str, name: &str, r: &TunnelReport) -> TunnelInfo {
    TunnelInfo {
        host_id: host_id.to_string(),
        host: name.to_string(),
        running: r.phase.active(),
        phase: phase_text(&r.phase),
        problem: matches!(
            r.phase,
            TunnelPhase::Retrying { .. } | TunnelPhase::Stopped { reason: Some(_) }
        ),
        forwards: rows(&r.forwards),
    }
}

/// Answers nothing: an unknown host key is not trusted and no password is
/// asked. Forwards that need approval start when the user confirmed them.
struct TunnelPrompter {
    approved: bool,
}

impl Prompter for TunnelPrompter {
    fn keyboard_interactive(
        &self,
        _name: String,
        _instructions: String,
        _prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }

    fn confirm_host_key(&self, _status: HostKeyStatus) -> BoxFuture<'static, bool> {
        Box::pin(async { false })
    }
}

impl CredentialPrompter for TunnelPrompter {
    fn ask_credentials(
        &self,
        _host: &Host,
        _username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }

    fn forward_trusted(&self, _host: HostId, _forward: &PortForward) -> bool {
        self.approved
    }
}

/// Gives a reconnecting tunnel the host's current target.
struct PhoneTargets {
    core: Weak<Core>,
    host_id: String,
}

impl TargetSource for PhoneTargets {
    fn fetch(&self) -> BoxFuture<'static, Fetched> {
        let fetched = match self.core.upgrade() {
            None => Fetched::Gone("OpnTerm is closing".into()),
            Some(core) => match core.tunnel_target(&self.host_id) {
                Ok(t) => Fetched::Target(Box::new(t)),
                Err(MobileError::Locked) => Fetched::Locked,
                Err(e) => Fetched::Gone(e.to_string()),
            },
        };
        Box::pin(async move { fetched })
    }
}

impl Core {
    fn tunnels(&self) -> std::sync::MutexGuard<'_, Tunnels> {
        self.tunnels.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The host's target with its saved forwards; an error when it is not
    /// an SSH host or has none.
    fn tunnel_target(&self, host_id: &str) -> Result<Target, MobileError> {
        let (mut target, ..) = self.target(host_id, None)?;
        let Target::Remote { host, forwards, .. } = &mut target else {
            return Err(MobileError::Invalid("Tunnels need an SSH host".into()));
        };
        if host.protocol != Protocol::Ssh {
            return Err(MobileError::Invalid("Tunnels need an SSH host".into()));
        }
        let on = PortForward::active(&host.settings.forwards);
        if on.is_empty() {
            return Err(MobileError::Invalid(format!(
                "{} has no port forwards",
                host.name
            )));
        }
        *forwards = on;
        Ok(target)
    }

    /// Ends the run history entry of a tunnel that stopped.
    fn tunnel_over(&self, mut t: PhoneTunnel) {
        let reason = match t.handle.report().phase {
            TunnelPhase::Stopped { reason } => reason,
            _ => None,
        };
        t.handle.stop();
        if let Some(mut e) = t.entry.take() {
            e.action_ended(reason.as_deref(), now_ms());
            self.log_run(e);
        }
    }

    /// Ends the entries of tunnels that stopped by themselves; they stay
    /// listed with why until stopped or started again.
    fn settle_tunnels(&self) {
        let ended: Vec<RunEntry> = self
            .tunnels()
            .values_mut()
            .filter(|t| !t.handle.report().phase.active())
            .filter_map(|t| {
                let reason = match t.handle.report().phase {
                    TunnelPhase::Stopped { reason } => reason,
                    _ => None,
                };
                t.entry.take().map(|mut e| {
                    e.action_ended(reason.as_deref(), now_ms());
                    e
                })
            })
            .collect();
        for e in ended {
            self.log_run(e);
        }
    }
}

#[uniffi::export]
impl Core {
    /// The tunnels this phone started, running ones first, then by host
    /// name; a stopped one stays until stopped or started again.
    pub fn tunnels_running(&self) -> Vec<TunnelInfo> {
        self.settle_tunnels();
        let mut out: Vec<TunnelInfo> = self
            .tunnels()
            .iter()
            .map(|(id, t)| tunnel_info(id, &t.name, &t.handle.report()))
            .collect();
        out.sort_by(|a, b| {
            b.running
                .cmp(&a.running)
                .then_with(|| a.host.to_lowercase().cmp(&b.host.to_lowercase()))
        });
        out
    }

    /// Host `host_id`'s tunnel: its state when this phone started one,
    /// else its saved forwards, stopped.
    pub fn host_tunnel(&self, host_id: String) -> Result<TunnelInfo, MobileError> {
        self.settle_tunnels();
        if let Some(t) = self.tunnels().get(&host_id) {
            return Ok(tunnel_info(&host_id, &t.name, &t.handle.report()));
        }
        let (target, ..) = self.target(&host_id, None)?;
        let Target::Remote { host, .. } = target else {
            return Err(MobileError::NotFound);
        };
        let mut info = tunnel_info(
            &host_id,
            &host.name,
            &TunnelReport::new(&PortForward::active(&host.settings.forwards)),
        );
        info.running = false;
        info.phase = if host.settings.forwards.is_empty() {
            "No port forwards: add them in the host editor, Tunnels".into()
        } else {
            "Not started".into()
        };
        for f in &mut info.forwards {
            f.detail = "Stopped".into();
        }
        Ok(info)
    }

    /// The forwards of `host_id` that need the user's yes before they
    /// start ("Remote 8080 -> localhost:3000"): remote ones, and ones open
    /// to other devices. Empty: Start needs no question.
    pub fn tunnel_approvals(&self, host_id: String) -> Result<Vec<String>, MobileError> {
        let target = self.tunnel_target(&host_id)?;
        let Target::Remote { forwards, .. } = target else {
            return Ok(Vec::new());
        };
        Ok(forwards
            .iter()
            .filter(|f| f.needs_approval())
            .map(PortForward::describe)
            .collect())
    }

    /// Starts host `host_id`'s forwards on a connection of their own.
    /// `approved`: the user said yes to [`Core::tunnel_approvals`]' list.
    /// A tunnel already running is left as it is.
    pub fn start_tunnel(
        self: Arc<Self>,
        host_id: String,
        approved: bool,
    ) -> Result<(), MobileError> {
        parse_id(&host_id)?;
        if self
            .tunnels()
            .get(&host_id)
            .is_some_and(|t| t.handle.report().phase.active())
        {
            return Ok(());
        }
        let first = self.tunnel_target(&host_id)?;
        let Target::Remote { host, forwards, .. } = &first else {
            return Err(MobileError::NotFound);
        };
        let name = host.name.clone();
        let mut entry = self.run_action(RunKind::Tunnel, "Tunnel", &host_id, Some(Again::Tunnel));
        if let Some(e) = &mut entry {
            e.detail = forwards
                .iter()
                .map(PortForward::describe)
                .collect::<Vec<_>>()
                .join(", ");
            self.record_run(e.clone());
        }
        let source = Arc::new(PhoneTargets {
            core: Arc::downgrade(&self),
            host_id: host_id.clone(),
        });
        let (handle, run) =
            opnterm_connect::tunnel(first, Arc::new(TunnelPrompter { approved }), source);
        self.runtime.spawn(run);
        let old = self.tunnels().insert(
            host_id,
            PhoneTunnel {
                name,
                handle,
                approved,
                entry,
            },
        );
        if let Some(old) = old {
            self.tunnel_over(old);
        }
        Ok(())
    }

    /// Stops host `host_id`'s tunnel (or takes a stopped one off the list).
    pub fn stop_tunnel(&self, host_id: String) {
        let t = self.tunnels().remove(&host_id);
        if let Some(t) = t {
            self.tunnel_over(t);
        }
    }

    /// Stops every tunnel (the notification's Disconnect all).
    pub fn stop_all_tunnels(&self) {
        let all: Vec<PhoneTunnel> = self.tunnels().drain().map(|(_, t)| t).collect();
        for t in all {
            self.tunnel_over(t);
        }
    }

    /// Waiting to reconnect: tries now. Stopped: starts it again, with the
    /// approval it had.
    pub fn restart_tunnel(self: Arc<Self>, host_id: String) -> Result<(), MobileError> {
        let again = {
            let tunnels = self.tunnels();
            match tunnels.get(&host_id) {
                Some(t) if t.handle.report().phase.active() => {
                    t.handle.nudge();
                    None
                }
                Some(t) => Some(t.approved),
                None => Some(false),
            }
        };
        match again {
            None => Ok(()),
            Some(approved) => {
                self.stop_tunnel(host_id.clone());
                self.start_tunnel(host_id, approved)
            }
        }
    }

    /// How many tunnels are connecting, connected or waiting to reconnect
    /// (the app keeps running in the background while there are some).
    pub fn tunnels_active(&self) -> u32 {
        self.tunnels()
            .values()
            .filter(|t| t.handle.report().phase.active())
            .count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::forward::ForwardState;

    fn forward(port: u16) -> PortForward {
        PortForward::local(port, "db", 5432)
    }

    #[test]
    fn a_tunnel_runs_only_the_forwards_that_are_on() {
        let off = PortForward {
            enabled: false,
            ..forward(5434)
        };
        let on = PortForward::active(&[forward(5433), off]);
        assert_eq!(on, vec![forward(5433)]);
    }

    #[test]
    fn a_report_is_shown_in_the_desktops_words() {
        let mut r = TunnelReport::new(&[forward(5433)]);
        let i = tunnel_info("h", "db box", &r);
        assert!(i.running);
        assert_eq!(i.phase, "Connecting");
        assert!(!i.problem);
        assert_eq!(i.forwards[0].title, "Local 5433 -> db:5432");

        r.phase = TunnelPhase::Running;
        r.forwards[0].state = ForwardState::Listening;
        let i = tunnel_info("h", "db box", &r);
        assert_eq!(i.phase, "Connected");
        assert!(
            i.forwards[0]
                .detail
                .starts_with("Listening on 127.0.0.1:5433")
        );

        r.phase = TunnelPhase::Stopped {
            reason: Some("host key not trusted".into()),
        };
        let i = tunnel_info("h", "db box", &r);
        assert!(!i.running);
        assert!(i.problem);
        assert_eq!(i.phase, "Stopped: host key not trusted");
    }
}
