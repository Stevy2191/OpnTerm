// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions from the apps: what the server gets to run a host by
//! itself (a sealed target), and a route that attaches to a session there
//! (or starts one). Shared by the desktop and the phone.

use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::model::{CredentialKind, Host, Protocol};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::session::{SessionEvent, SessionHandle};
use opnterm_proto::server_sessions as ss;
use opnterm_sync::server_run::{algorithm_names, known_keys};
use zeroize::Zeroizing;

use crate::ConnectPlan;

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

/// Why a tab doesn't run on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// It can't now: the tab connects from this device, saying why (Q8).
    Unavailable(String),
    /// The account (or the server) runs as many sessions as allowed: the
    /// tab stops and lists them, to end one (#116).
    AtLimit(String),
}

impl From<String> for RouteError {
    fn from(why: String) -> Self {
        Self::Unavailable(why)
    }
}

impl From<RouteError> for String {
    fn from(e: RouteError) -> Self {
        match e {
            RouteError::Unavailable(why) | RouteError::AtLimit(why) => why,
        }
    }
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
    ) -> Result<(uuid::Uuid, SessionHandle), RouteError> {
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
            return Err(format!("its session on the server is gone: {lost}").into());
        }
        let running = self.start(ss::Kind::Terminal, Some(sz)).await?;
        attach_terminal(&self.client, &self.shared, running.id, sz)
            .await
            .map(|a| (running.id, a.handle))
            .map_err(|e| e.user_message().into())
    }

    /// Starts a session of `kind` on the server.
    pub async fn start(
        &self,
        kind: ss::Kind,
        size: Option<ss::Size>,
    ) -> Result<ss::Running, RouteError> {
        use opnterm_sync::server_run::{Start, StartError, start};
        let target = self
            .target
            .as_ref()
            .map_err(|e| RouteError::Unavailable(e.clone()))?;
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
            Err(StartError::AtLimit(why)) => Err(RouteError::AtLimit(why)),
            Err(StartError::Unavailable(why)) => Err(why.into()),
            Err(StartError::HostKeyUnknown { host, .. }) => Err(format!(
                "the key of {host} isn\u{2019}t trusted yet; check it here first"
            )
            .into()),
            Err(StartError::HostKeyChanged { host, .. }) => {
                Err(format!("the host key of {host} changed").into())
            }
            Err(StartError::Failed(m)) => Err(format!("the server could not connect: {m}").into()),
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
