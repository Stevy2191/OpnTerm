// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions from the apps: a route that attaches to a session on
//! the server or starts one there by its host's id. The server connects
//! with what the host's workspace says, as last synced (#131). Shared by
//! the desktop and the phone.

use opnterm_core::session::{SessionEvent, SessionHandle};
use opnterm_proto::server_sessions as ss;

/// Why a tab doesn't run on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// It can't now: the tab connects from this device, saying why (Q8).
    Unavailable(String),
    /// The account (or the server) runs as many sessions as allowed: the
    /// tab stops and lists them, to end one (#116).
    AtLimit(String),
    /// A Windows host refused the login: the tab stops, and isn't tried
    /// again by itself, which could lock the account.
    SignInRefused(String),
    /// The server runs no sessions for the account (an older server's
    /// setting): this device connects by itself, with nothing to say.
    Direct,
}

impl RouteError {
    /// What the tab says as it connects from this device instead.
    pub fn note(self) -> Option<String> {
        match self {
            Self::Unavailable(why) | Self::AtLimit(why) | Self::SignInRefused(why) => Some(why),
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
            RouteError::Unavailable(why)
            | RouteError::AtLimit(why)
            | RouteError::SignInRefused(why) => why,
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
    /// An approved request for starting the session, when a rule holds it
    /// (#110): the server takes it once.
    pub approval: Option<uuid::Uuid>,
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

    /// Starts a Files session on the server. Returns it with its SFTP, as a
    /// byte stream.
    pub async fn files(&mut self) -> Result<(ss::Running, tokio::io::DuplexStream), String> {
        let running = self.start(ss::Kind::Files, None).await?;
        match opnterm_sync::attach::attach_sftp(&self.client, &self.shared, running.id).await {
            Ok(stream) => Ok((running, stream)),
            Err(e) => {
                self.end(running.id).await;
                Err(e.user_message())
            }
        }
    }

    /// Ends a session it started.
    pub async fn end(&mut self, id: uuid::Uuid) {
        let _ = opnterm_sync::end_server_session(&self.client, &self.shared, id).await;
    }

    /// Starts a session of `kind` on the server.
    pub async fn start(
        &mut self,
        kind: ss::Kind,
        size: Option<ss::Size>,
    ) -> Result<ss::Running, RouteError> {
        use opnterm_sync::server_run::{Start, StartError, start};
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
            Err(StartError::SignInRefused(why)) => Err(RouteError::SignInRefused(why)),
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
