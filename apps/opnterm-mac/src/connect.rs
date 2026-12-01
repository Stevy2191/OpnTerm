// SPDX-License-Identifier: GPL-3.0-or-later
//! Glue between a [`ConnectPlan`] (from `opnterm-state`) and
//! `opnterm-connect`: the target to open, error texts, the log folder.

use std::path::PathBuf;

use opnterm_connect::{ConnectError, Target};
use opnterm_core::forward::PortForward;
use opnterm_ssh::client::SshError;
use opnterm_state::ConnectPlan;

/// The target for `plan`. `tmux_session`: start inside this tmux session
/// (attach or create) instead of the login shell; SSH only. Starts no port
/// forwards: a terminal tab sets them with [`with_forwards`].
pub fn target(plan: &ConnectPlan, tmux_session: Option<&str>) -> Target {
    let command = match (plan.host.protocol, tmux_session) {
        (opnterm_core::model::Protocol::Ssh, Some(s)) => Some(opnterm_state::tmux_command(s)),
        _ => None,
    };
    Target::Remote {
        host: plan.host.clone(),
        settings: plan.settings.clone(),
        known_hosts: plan.known_hosts.clone(),
        command,
        forwards: Vec::new(),
        jumps: plan.jumps.clone(),
    }
}

/// `target` with these port forwards started once its shell is open.
pub fn with_forwards(mut target: Target, list: Vec<PortForward>) -> Target {
    if let Target::Remote { forwards, .. } = &mut target {
        *forwards = list;
    }
    target
}

/// The text shown in a tab's banner (and the editor's test result).
pub fn error_text(e: &ConnectError) -> String {
    match e {
        ConnectError::Cancelled => "connection cancelled".into(),
        ConnectError::Ssh(SshError::HostKeyRejected) => "host key not trusted".into(),
        ConnectError::Ssh(SshError::HostKeyMismatch { expected, got }) => {
            format!("the host key changed (expected {expected}, got {got}); this may be an attack")
        }
        e => format!("could not connect: {e}"),
    }
}

/// Why an automatic reconnect failed, saying what to do when it stopped
/// because it needs the user.
pub fn auto_retry_text(e: &ConnectError) -> String {
    match e {
        ConnectError::Cancelled => {
            "signing in again needs a password; choose Reconnect to enter it".into()
        }
        ConnectError::Ssh(SshError::HostKeyRejected) => {
            "the host key needs checking; choose Reconnect to see it".into()
        }
        ConnectError::Jump { host, error } => format!("{} (at {host})", auto_retry_text(error)),
        e => error_text(e),
    }
}

/// The saved and the new fingerprint, when the host key changed.
pub fn mismatch_of(e: &ConnectError) -> Option<(String, String)> {
    match e {
        ConnectError::Ssh(SshError::HostKeyMismatch { expected, got }) => {
            Some((expected.clone(), got.clone()))
        }
        _ => None,
    }
}

/// What to do with a tab's session log when a connection opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogAction {
    Start,
    Stop,
    Keep,
}

/// `want`: the host logs sessions; `has`: the tab already writes a log.
pub fn log_action(want: bool, has: bool) -> LogAction {
    match (want, has) {
        (true, false) => LogAction::Start,
        (false, true) => LogAction::Stop,
        _ => LogAction::Keep,
    }
}

/// `~/OpnTerm Logs`.
pub fn log_dir() -> PathBuf {
    opnterm_state::log_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::model::*;
    use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};
    use opnterm_state::connect_plan;

    #[test]
    fn target_carries_host_settings_and_known_hosts() {
        let w = Workspace {
            id: Default::default(),
            name: "w".into(),
            kind: WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        let mut h = Host {
            id: Default::default(),
            workspace: w.id,
            folder: None,
            name: "sshd".into(),
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: Some(2222),
            order_key: opnterm_core::order::OrderKey::first(),
            settings: HostSettings::default(),
        };
        h.settings.algorithms =
            Inheritable::Value(opnterm_core::algorithms::AlgorithmPolicy::with_legacy());
        let snap = WorkspaceSnapshot {
            hosts: vec![h.clone()],
            known_hosts: vec![KnownHostEntry {
                host: "127.0.0.1".into(),
                port: 2222,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "SHA256:x".into(),
            }],
            ..Default::default()
        };
        let plan = connect_plan(&h, &snap, &w);
        match target(&plan, Some("opnterm-x")) {
            Target::Remote {
                host,
                settings,
                known_hosts,
                command,
                forwards,
                jumps,
            } => {
                assert!(forwards.is_empty());
                assert_eq!(jumps, Ok(Vec::new()));
                let command = command.unwrap();
                assert!(command.contains("new-session -A -s"));
                assert!(command.contains("opnterm-x"));
                assert_eq!(host, h);
                assert!(settings.algorithms.value.legacy_enabled);
                assert_eq!(known_hosts.len(), 1);
            }
            Target::Local => panic!("remote expected"),
        }
    }

    #[test]
    fn auto_retry_texts() {
        assert_eq!(
            auto_retry_text(&ConnectError::Cancelled),
            "signing in again needs a password; choose Reconnect to enter it"
        );
        assert_eq!(
            auto_retry_text(&ConnectError::Jump {
                host: "bastion".into(),
                error: Box::new(ConnectError::Ssh(SshError::HostKeyRejected)),
            }),
            "the host key needs checking; choose Reconnect to see it (at bastion)"
        );
        assert_eq!(
            auto_retry_text(&ConnectError::Io("timed out".into())),
            "could not connect: timed out"
        );
    }

    #[test]
    fn error_texts() {
        assert_eq!(error_text(&ConnectError::Cancelled), "connection cancelled");
        assert_eq!(
            error_text(&ConnectError::Ssh(SshError::AuthFailed)),
            "could not connect: authentication failed"
        );
        assert!(
            error_text(&ConnectError::Ssh(SshError::HostKeyMismatch {
                expected: "A".into(),
                got: "B".into()
            }))
            .contains("expected A, got B")
        );
        assert!(log_dir().ends_with("OpnTerm Logs"));
        assert_eq!(
            mismatch_of(&ConnectError::Ssh(SshError::HostKeyMismatch {
                expected: "A".into(),
                got: "B".into()
            })),
            Some(("A".into(), "B".into()))
        );
        assert_eq!(mismatch_of(&ConnectError::Cancelled), None);
    }

    #[test]
    fn log_actions() {
        assert_eq!(log_action(true, false), LogAction::Start);
        assert_eq!(log_action(true, true), LogAction::Keep);
        assert_eq!(log_action(false, true), LogAction::Stop);
        assert_eq!(log_action(false, false), LogAction::Keep);
    }
}
