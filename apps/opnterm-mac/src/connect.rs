// SPDX-License-Identifier: GPL-3.0-or-later
//! Glue between a [`ConnectPlan`] (from `opnterm-state`) and
//! `opnterm-connect`: the target to open, error texts, the log folder;
//! and what the server gets for a host set to server sessions.

use std::path::PathBuf;

use opnterm_connect::{ConnectError, Dialer, Target};
use opnterm_core::forward::PortForward;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::model::{CredentialKind, Host, Protocol};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::session::{SessionEvent, SessionHandle};
use opnterm_proto::server_sessions as ss;
use opnterm_ssh::client::SshError;
use opnterm_state::ConnectPlan;
use opnterm_sync::server_run::{algorithm_names, known_keys};
use zeroize::Zeroizing;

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

/// One hop of a server session's target.
fn sealed_hop(
    host: &Host,
    settings: &EffectiveSettings,
    known: &[KnownHostEntry],
    jump: Option<ss::Target>,
) -> Result<ss::Target, String> {
    let name = &host.name;
    let protocol = match host.protocol {
        Protocol::Ssh => ss::Protocol::Ssh,
        Protocol::Telnet => ss::Protocol::Telnet,
        p => {
            return Err(format!(
                "{name} uses {p:?}, which the server doesn\u{2019}t run"
            ));
        }
    };
    let port = host
        .effective_port()
        .ok_or_else(|| format!("{name} has no port"))?;
    let address = host.address.trim().to_string();
    let (username, secret) = if protocol == ss::Protocol::Telnet {
        (String::new(), ss::Secret::None)
    } else {
        let cred = match &settings.credential.value {
            ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => c,
            ResolvedCredential::AskEveryTime => {
                return Err(format!(
                    "{name} asks for its login when connecting, which the server can\u{2019}t do"
                ));
            }
            ResolvedCredential::MissingSaved(_) => {
                return Err(format!("the saved credential of {name} is missing"));
            }
        };
        if cred.kind.secret_missing() {
            return Err(format!(
                "the credential of {name} has no password or key saved"
            ));
        }
        let secret = match &cred.kind {
            CredentialKind::VaultPassword { password } => ss::Secret::Password {
                password: Zeroizing::new(password.expose().to_string()),
            },
            CredentialKind::VaultKey {
                private_key,
                passphrase,
            } => ss::Secret::Key {
                private_key: Zeroizing::new(private_key.expose().to_string()),
                passphrase: passphrase
                    .as_ref()
                    .map(|p| Zeroizing::new(p.expose().to_string())),
            },
            CredentialKind::Agent { .. } => {
                return Err(format!(
                    "{name} signs in with the SSH agent on this computer, which the server \
                     can\u{2019}t use"
                ));
            }
            CredentialKind::AskEveryTime => {
                return Err(format!(
                    "{name} asks for its login when connecting, which the server can\u{2019}t do"
                ));
            }
        };
        (cred.username.clone(), secret)
    };
    let mine: Vec<KnownHostEntry> = known
        .iter()
        .filter(|k| k.port == port && k.host.eq_ignore_ascii_case(&address))
        .cloned()
        .collect();
    Ok(ss::Target {
        protocol,
        address,
        port,
        username,
        secret,
        known_hosts: known_keys(&mine),
        jump: jump.map(Box::new),
        algorithms: algorithm_names(&settings.algorithms.value),
    })
}

/// The server sessions level a host's setting asks for (the server may
/// still fall back from level 2 to level 1).
pub fn level_of(s: opnterm_core::model::ServerSessions) -> ss::Level {
    match s {
        opnterm_core::model::ServerSessions::Stored => ss::Level::Stored,
        _ => ss::Level::PerSession,
    }
}

/// What the server needs to run `plan`'s host by itself (server
/// sessions), or why it can't, in which case the app connects as usual.
/// `forwards`: the host has port forwards, which run on this computer.
pub fn server_target(plan: &ConnectPlan, forwards: bool) -> Result<ss::Target, String> {
    let name = &plan.host.name;
    if forwards {
        return Err(format!(
            "{name} has port forwards, which run on this computer"
        ));
    }
    let jumps = plan.jumps.as_ref().map_err(|e| e.to_string())?;
    // Only the first connection runs a proxy command.
    let first_proxy = match jumps.first() {
        Some(j) => j
            .settings
            .proxy_command
            .value
            .is_some()
            .then(|| j.host.name.clone()),
        None => plan
            .settings
            .proxy_command
            .value
            .is_some()
            .then(|| name.clone()),
    };
    if let Some(h) = first_proxy {
        return Err(format!(
            "{h} connects through a proxy command, which runs on this computer"
        ));
    }
    let mut jump = None;
    for j in jumps {
        if j.host.protocol != Protocol::Ssh {
            return Err(format!("the jump host {} is not an SSH host", j.host.name));
        }
        jump = Some(sealed_hop(&j.host, &j.settings, &plan.known_hosts, jump)?);
    }
    sealed_hop(&plan.host, &plan.settings, &plan.known_hosts, jump)
}

/// How a host tab reaches its host through the server (server sessions).
pub struct ServerRoute {
    pub client: std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
    pub shared: opnterm_sync::SharedSession,
    /// The sessions key pinned on this computer for the account.
    pub pinned: Option<[u8; 32]>,
    /// The host's id in the vault.
    pub host: uuid::Uuid,
    /// What to hand over, or why it can't be (from [`server_target`]).
    pub target: Result<ss::Target, String>,
    pub command: Option<String>,
    /// The session this tab was attached to, to attach to again.
    pub attached: Option<uuid::Uuid>,
    /// Level 1 (handed over per session) or 2 (kept on the server).
    pub level: ss::Level,
    /// Level 2: the server collects the host's metrics.
    pub metrics: bool,
}

impl ServerRoute {
    /// Attaches to the tab's session if it still runs, else starts one.
    /// `Err`: why not, and the tab connects as usual. A host key the
    /// server hasn't seen trusted is checked on this computer that way
    /// (and handed over next time).
    pub async fn open(
        self,
        size: opnterm_core::session::TermSize,
    ) -> Result<(uuid::Uuid, SessionHandle), String> {
        use opnterm_sync::attach::attach_terminal;
        let sz = ss::Size {
            cols: size.cols,
            rows: size.rows,
        };
        let mut lost = None;
        if let Some(id) = self.attached {
            match attach_terminal(&self.client, &self.shared, id, sz).await {
                Ok(a) => return Ok((id, a.handle)),
                Err(e) => lost = Some(e.user_message()),
            }
        }
        if let (Err(_), Some(lost)) = (&self.target, lost) {
            return Err(format!("its session on the server is gone: {lost}"));
        }
        let running = self.start(ss::Kind::Terminal, Some(sz)).await?;
        attach_terminal(&self.client, &self.shared, running.id, sz)
            .await
            .map(|a| (running.id, a.handle))
            .map_err(|e| e.user_message())
    }

    /// A Files session on the server, with SFTP open on it. Closing the
    /// Files tab leaves it, and the server ends it a minute later.
    pub async fn open_files(self) -> Result<opnterm_ssh::sftp::Sftp, String> {
        let running = self.start(ss::Kind::Files, None).await?;
        let opened =
            match opnterm_sync::attach::attach_sftp(&self.client, &self.shared, running.id).await {
                Ok(stream) => opnterm_ssh::sftp::Remote::new(stream)
                    .await
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.user_message()),
            };
        match opened {
            Ok(r) => Ok(opnterm_ssh::sftp::Sftp::over(r)),
            Err(why) => {
                let _ =
                    opnterm_sync::end_server_session(&self.client, &self.shared, running.id).await;
                Err(why)
            }
        }
    }

    async fn start(&self, kind: ss::Kind, size: Option<ss::Size>) -> Result<ss::Running, String> {
        use opnterm_sync::server_run::{Start, StartError, start};
        let target = self.target.as_ref().map_err(Clone::clone)?;
        let started = start(
            &self.client,
            &self.shared,
            Start {
                pinned: self.pinned.as_ref(),
                user: self.shared.user().id,
                host: self.host,
                target,
                kind,
                size,
                command: self.command.clone().filter(|_| kind == ss::Kind::Terminal),
                level: self.level,
                metrics: self.metrics,
            },
        )
        .await;
        match started {
            Ok(r) => Ok(r),
            Err(StartError::Unavailable(why)) => Err(why),
            Err(StartError::HostKeyUnknown { host, .. }) => Err(format!(
                "the key of {host} isn\u{2019}t trusted yet; check it here first"
            )),
            Err(StartError::HostKeyChanged { host, .. }) => {
                Err(format!("the host key of {host} changed"))
            }
            Err(StartError::Failed(m)) => Err(format!("the server could not connect: {m}")),
        }
    }
}

/// `session` with `note` shown first, as its own line (why it runs where
/// it does). Needs a tokio runtime.
pub fn with_note(session: SessionHandle, note: String) -> SessionHandle {
    let SessionHandle { mut events, input } = session;
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move {
        let line = format!("\x1b[2m[{note}]\x1b[0m\r\n");
        if tx
            .send(SessionEvent::Data(line.into_bytes().into()))
            .await
            .is_err()
        {
            return;
        }
        while let Some(e) = events.recv().await {
            if tx.send(e).await.is_err() {
                break;
            }
        }
    });
    SessionHandle { events: rx, input }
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
