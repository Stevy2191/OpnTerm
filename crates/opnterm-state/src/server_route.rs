// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions from the apps: a route that attaches to a session on
//! the server or starts one there by its host's id. The server connects
//! with what the host's workspace says, as last synced (#131). Shared by
//! the desktop and the phone.

use opnterm_core::session::{SessionEvent, SessionHandle};
use opnterm_proto::server_sessions as ss;

use crate::ConnectPlan;

/// Why a tab doesn't run on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// It can't now: the tab connects from this device, saying why (Q8).
    Unavailable(String),
    /// The account (or the server) runs as many sessions as allowed: the
    /// tab stops and lists them, to end one (#116).
    AtLimit(String),
    /// Connect from Automatic, and this device reaches the host (#103), or
    /// server sessions are off for the account: this device connects by
    /// itself, with nothing to say.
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
            RouteError::Direct => "this device connects by itself".into(),
        }
    }
}

/// See [`ServerRoute::unsent`].
pub type Unsent = std::pin::Pin<Box<dyn Future<Output = bool> + Send>>;

/// How long a start waits for this device's changes to reach the server.
pub const UNSENT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How a host tab reaches its host through the server (server sessions).
pub struct ServerRoute {
    pub client: std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
    pub shared: opnterm_sync::SharedSession,
    /// The host's id in the vault.
    pub host: uuid::Uuid,
    /// Why no session may start there (server sessions are off for the
    /// host); attaching again still works.
    pub off: Option<String>,
    /// This device starts none of the host's port forwards for the tab.
    pub no_forwards: bool,
    /// The host's workspace has changes the server doesn't have yet: sends
    /// them, and says whether it has them now. A start waits for it, or it
    /// would connect with the old address or login.
    pub unsent: Option<Unsent>,
    pub command: Option<String>,
    /// The session this tab was attached to, to attach to again.
    pub attached: Option<uuid::Uuid>,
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
    /// (and syncs to the server for next time).
    pub async fn open(
        mut self,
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
        if let (Some(_), Some(lost)) = (&self.off, lost) {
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
        &mut self,
        kind: ss::Kind,
        size: Option<ss::Size>,
    ) -> Result<ss::Running, RouteError> {
        use opnterm_sync::server_run::{Start, StartError, start};
        if let Some(reach) = &self.automatic
            && reaches(reach).await
        {
            return Err(RouteError::Direct);
        }
        if let Some(why) = &self.off {
            return Err(why.clone().into());
        }
        if let Some(sent) = self.unsent.take()
            && !tokio::time::timeout(UNSENT_WAIT, sent)
                .await
                .unwrap_or(false)
        {
            return Err(
                "it doesn\u{2019}t have this device\u{2019}s latest changes yet"
                    .to_string()
                    .into(),
            );
        }
        let started = start(
            &self.client,
            &self.shared,
            Start {
                host: self.host,
                no_forwards: self.no_forwards,
                kind,
                size,
                command: self.command.clone().filter(|_| kind == ss::Kind::Terminal),
                approval: self.approval,
            },
        )
        .await;
        match started {
            Ok(r) => Ok(r),
            Err(StartError::AtLimit(why)) => Err(RouteError::AtLimit(why)),
            Err(StartError::Unavailable(why)) => Err(why.into()),
            Err(StartError::Off) => Err(RouteError::Direct),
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
