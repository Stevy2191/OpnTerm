// SPDX-License-Identifier: GPL-3.0-or-later
//! Glue between a [`ConnectPlan`] (from `opnterm-state`) and
//! `opnterm-connect`: the target to open, error texts, the log folder;
//! and Files on the server (the rest of server sessions is in
//! `opnterm_state::server_route`, shared with the phone).

use std::path::PathBuf;

use opnterm_connect::{ConnectError, Dialer, Target};
use opnterm_core::forward::PortForward;
use opnterm_proto::server_sessions as ss;
use opnterm_ssh::client::SshError;
use opnterm_state::ConnectPlan;
pub use opnterm_state::server_route::{ServerRoute, level_of, server_target, with_note};

/// The target for `plan`. `tmux_session`: start inside this tmux session
/// (attach or create) instead of the login shell; SSH only. Starts no port
/// forwards: a terminal tab sets them with [`with_forwards`]. `dialer`
/// makes the first connection (see `opnterm_ui::networks::dialer`).
pub fn target(plan: &ConnectPlan, tmux_session: Option<&str>, dialer: Dialer) -> Target {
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
        dialer,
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
        // "Only when away": the network is the trusted way, so a changed
        // key there is reported (a different key on the direct way is not).
        ConnectError::Paths { network, .. } => mismatch_of(network),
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

/// A Files session on the server, with SFTP open on it. Closing the
/// Files tab leaves it, and the server ends it a minute later.
pub async fn open_files(
    route: ServerRoute,
) -> Result<(opnterm_ssh::sftp::Sftp, crate::host_stats::ServerExec), String> {
    let running = route.start(ss::Kind::Files, None).await?;
    let opened =
        match opnterm_sync::attach::attach_sftp(&route.client, &route.shared, running.id).await {
            Ok(stream) => opnterm_ssh::sftp::Remote::new(stream)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.user_message()),
        };
    match opened {
        Ok(r) => Ok((
            opnterm_ssh::sftp::Sftp::over(r),
            crate::host_stats::ServerExec {
                client: route.client.clone(),
                shared: route.shared.clone(),
                session: running.id,
            },
        )),
        Err(why) => {
            let _ =
                opnterm_sync::end_server_session(&route.client, &route.shared, running.id).await;
            Err(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::{CredentialId, HostId};
    use opnterm_core::model::*;
    use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};
    use opnterm_core::secret::Secret;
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
        match target(&plan, Some("opnterm-x"), Dialer::Direct) {
            Target::Remote {
                host,
                settings,
                known_hosts,
                command,
                forwards,
                jumps,
                dialer,
            } => {
                assert!(dialer.network_name().is_none());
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

    fn snapshot_with(hosts: Vec<Host>, creds: Vec<Credential>) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            hosts,
            credentials: creds,
            known_hosts: vec![
                KnownHostEntry {
                    host: "bastion.lan".into(),
                    port: 22,
                    algorithm: "ssh-ed25519".into(),
                    fingerprint_sha256: "SHA256:b".into(),
                },
                KnownHostEntry {
                    host: "other.lan".into(),
                    port: 22,
                    algorithm: "ssh-ed25519".into(),
                    fingerprint_sha256: "SHA256:o".into(),
                },
            ],
            ..Default::default()
        }
    }

    fn host(w: &Workspace, name: &str, protocol: Protocol) -> Host {
        Host {
            id: HostId::new(),
            workspace: w.id,
            folder: None,
            name: name.into(),
            protocol,
            address: format!(" {name}.lan "),
            port: None,
            order_key: opnterm_core::order::OrderKey::first(),
            settings: HostSettings::default(),
        }
    }

    #[test]
    fn what_the_server_gets_for_server_sessions() {
        let w = Workspace {
            id: Default::default(),
            name: "w".into(),
            kind: WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        let cred = Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: w.id,
            name: "admin".into(),
            username: "admin".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("pw"),
            },
        };
        let mut bastion = host(&w, "bastion", Protocol::Ssh);
        bastion.settings.credential = CredentialChoice::Saved(cred.id);
        let mut switch = host(&w, "switch", Protocol::Telnet);
        switch.settings.jump_host = Inheritable::Value(Some(bastion.id));
        let snap = snapshot_with(vec![bastion.clone(), switch.clone()], vec![cred.clone()]);
        let t = server_target(&connect_plan(&switch, &snap, &w), false).unwrap();
        assert_eq!(
            (t.protocol, t.address.as_str(), t.port),
            (ss::Protocol::Telnet, "switch.lan", 23)
        );
        assert!(matches!(t.secret, ss::Secret::None));
        let j = t.jump.as_deref().unwrap();
        assert_eq!(
            (j.address.as_str(), j.username.as_str()),
            ("bastion.lan", "admin")
        );
        assert!(
            matches!(&j.secret, ss::Secret::Password { password } if password.as_str() == "pw")
        );
        // Only that hop's keys.
        assert_eq!(j.known_hosts.len(), 1);
        assert_eq!(j.known_hosts[0].fingerprint_sha256, "SHA256:b");
        assert!(!j.algorithms.is_empty());

        // What only this computer can do stays here.
        let plan = connect_plan(&bastion, &snap, &w);
        assert!(
            server_target(&plan, true)
                .unwrap_err()
                .contains("port forwards")
        );
        let mut proxied = bastion.clone();
        proxied.settings.proxy_command = Inheritable::Value(Some("nc %h %p".into()));
        let plan = connect_plan(&proxied, &snap, &w);
        assert!(
            server_target(&plan, false)
                .unwrap_err()
                .contains("proxy command")
        );
        let mut agent = cred.clone();
        agent.kind = CredentialKind::Agent {
            socket: None,
            key_hint: None,
        };
        let snap2 = snapshot_with(vec![bastion.clone()], vec![agent]);
        let plan = connect_plan(&bastion, &snap2, &w);
        assert!(
            server_target(&plan, false)
                .unwrap_err()
                .contains("SSH agent")
        );
        let lone = host(&w, "lone", Protocol::Ssh);
        let plan = connect_plan(&lone, &snapshot_with(vec![lone.clone()], vec![]), &w);
        assert!(
            server_target(&plan, false)
                .unwrap_err()
                .contains("asks for its login")
        );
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
        // A network's failure says which network.
        let e = ConnectError::Network {
            network: "Home".into(),
            error: opnterm_connect::NetworkError::Wg(
                opnterm_connect::network::WgError::NoHandshake {
                    endpoint: "home.example.com:51820".into(),
                    secs: 10,
                },
            ),
        };
        assert_eq!(
            error_text(&e),
            "could not connect: Home (WireGuard): no handshake with home.example.com:51820 \
             after 10 s: check the endpoint and that this device's public key is on the router"
        );
    }

    #[test]
    fn log_actions() {
        assert_eq!(log_action(true, false), LogAction::Start);
        assert_eq!(log_action(true, true), LogAction::Keep);
        assert_eq!(log_action(false, true), LogAction::Stop);
        assert_eq!(log_action(false, false), LogAction::Keep);
    }
}
