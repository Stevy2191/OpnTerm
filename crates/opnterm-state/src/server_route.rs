// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions from the apps: what the server gets to run a host by
//! itself (a sealed target), and a route that attaches to a session there
//! (or starts one). Shared by the desktop and the phone.

use opnterm_core::hub_target::{has_forwards, target_through};
use opnterm_core::session::{SessionEvent, SessionHandle};
use opnterm_proto::server_sessions as ss;

use crate::ConnectPlan;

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
    if forwards {
        return Err(has_forwards(&plan.host.name));
    }
    target_through(&plan.host, &plan.settings, &plan.jumps, &plan.known_hosts)
}

/// Why a tab doesn't run on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// It can't now: the tab connects from this device, saying why (Q8).
    Unavailable(String),
    /// The account (or the server) runs as many sessions as allowed: the
    /// tab stops and lists them, to end one (#116).
    AtLimit(String),
    /// Connect from Automatic, and this device reaches the host: it
    /// connects by itself, with nothing to say (#103).
    Direct,
}

impl RouteError {
    /// What the tab says as it connects from this device instead.
    pub fn note(self) -> Option<String> {
        match self {
            Self::Unavailable(why) | Self::AtLimit(why) => Some(why),
            Self::Direct => None,
        }
    }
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
            RouteError::Direct => "this device reaches the host".into(),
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
    /// Level 2: mounts and filesystem types the server's disk alerts skip.
    pub ignore_mounts: Vec<String>,
    /// Level 2: the rest of the host's Monitoring settings.
    pub monitor: opnterm_proto::level2::MonitorExtras,
    /// Connect from Automatic: where this device looks first (see
    /// [`automatic_check`]); `None`: Server.
    pub automatic: Option<Reach>,
    /// An approved request for starting the session, when a rule holds it
    /// (#110): the server takes it once.
    pub approval: Option<uuid::Uuid>,
}

/// Where a device checks it can reach a host (Connect from Automatic).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// It goes through a WireGuard network of this device: it can.
    Network,
    /// A TCP connection to this address and port answers in time.
    Tcp(String, u16),
}

/// How long a device waits for the host to answer before Automatic uses
/// the server.
pub const AUTOMATIC_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// What Connect from Automatic checks for `plan`: the first jump host's
/// address if it goes through one, else the host's; `None` when the host
/// isn't set to Automatic.
pub fn automatic_check(plan: &ConnectPlan) -> Option<Reach> {
    if !plan.host.settings.about.automatic {
        return None;
    }
    if matches!(plan.network, crate::host_draft::NetworkPlan::Through(_)) {
        return Some(Reach::Network);
    }
    let first = match &plan.jumps {
        Ok(j) => j.first().map(|h| &h.host),
        Err(_) => None,
    }
    .unwrap_or(&plan.host);
    Some(Reach::Tcp(
        first.address.clone(),
        first.effective_port().unwrap_or(22),
    ))
}

/// Whether this device reaches `reach` within [`AUTOMATIC_WAIT`].
pub async fn reaches(reach: &Reach) -> bool {
    match reach {
        Reach::Network => true,
        Reach::Tcp(address, port) => matches!(
            tokio::time::timeout(
                AUTOMATIC_WAIT,
                tokio::net::TcpStream::connect((address.as_str(), *port)),
            )
            .await,
            Ok(Ok(_))
        ),
    }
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
        if let Some(reach) = &self.automatic
            && reaches(reach).await
        {
            return Err(RouteError::Direct);
        }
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
                ignore_mounts: self.ignore_mounts.clone(),
                monitor: self.monitor.clone(),
                approval: self.approval,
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

#[cfg(test)]
mod automatic_tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn a_host_that_answers_is_reached_and_a_closed_port_is_not() {
        let rt = rt();
        rt.block_on(async {
            let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = open.local_addr().unwrap().port();
            assert!(reaches(&Reach::Tcp("127.0.0.1".into(), port)).await);
            drop(open);
            assert!(!reaches(&Reach::Tcp("127.0.0.1".into(), port)).await);
            assert!(reaches(&Reach::Network).await);
        });
    }
}
