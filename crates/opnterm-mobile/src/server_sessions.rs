// SPDX-License-Identifier: GPL-3.0-or-later
//! The account's sessions on the server, for the phone (#116): the list a
//! terminal shows when the server refused it at the session limit, with
//! End for each and End all detached.

use std::time::Duration;

use opnterm_sync::server_tabs::{end_all_detached_label, limit_body, limit_title, viewers_text};

use crate::MobileError;
use crate::core::{Core, parse_id};

/// How long the phone waits for the server.
const WAIT: Duration = Duration::from_secs(8);

/// A session running on the server.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerSessionRow {
    pub id: String,
    /// The host's name, or its address when it isn't in an unlocked workspace.
    pub host: String,
    /// "Detached", "1 device attached".
    pub state: String,
    pub detached: bool,
    /// "terminal" or "files".
    pub kind: String,
    /// When it started, as the phone shows times ("14:02").
    pub started: String,
}

/// The sessions of the account a host's workspace is signed in with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerSessionsInfo {
    /// "You have 5 of 5 sessions running on the server".
    pub limit_title: String,
    /// "End one to open … there, or connect from this device instead."
    pub limit_body: String,
    pub sessions: Vec<ServerSessionRow>,
    /// Sessions the account may have at once.
    pub max_per_user: u32,
    /// "End all detached (3)"; `None` when none is detached.
    pub end_all_detached: Option<String>,
}

#[uniffi::export]
impl Core {
    /// The sessions on the server of the account host `host_id`'s workspace
    /// is signed in with. Blocks: call it off the main thread.
    pub fn server_sessions_for(&self, host_id: String) -> Result<ServerSessionsInfo, MobileError> {
        let (client, shared, names, this) = self.account_for(&host_id)?;
        let list = self
            .runtime
            .block_on(async {
                tokio::time::timeout(
                    WAIT,
                    opnterm_sync::running_server_sessions(&client, &shared),
                )
                .await
            })
            .map_err(|_| MobileError::Invalid("The server didn\u{2019}t answer.".into()))?
            .map_err(|e| MobileError::Invalid(e.user_message()))?;
        let detached = list.sessions.iter().filter(|r| r.viewers == 0).count();
        let mut sessions: Vec<ServerSessionRow> = list
            .sessions
            .iter()
            .map(|r| ServerSessionRow {
                id: r.id.to_string(),
                host: names
                    .iter()
                    .find(|(id, _)| *id == r.host)
                    .map_or_else(|| r.address.clone(), |(_, n)| n.clone()),
                state: viewers_text(r.viewers),
                detached: r.viewers == 0,
                kind: match r.kind {
                    opnterm_proto::server_sessions::Kind::Terminal => "terminal".into(),
                    opnterm_proto::server_sessions::Kind::Files => "files".into(),
                },
                started: opnterm_state::clock(r.started * 1000),
            })
            .collect();
        sessions.sort_by(|a, b| (!a.detached, &a.host).cmp(&(!b.detached, &b.host)));
        Ok(ServerSessionsInfo {
            limit_title: limit_title(&list),
            limit_body: limit_body(&this),
            sessions,
            max_per_user: list.max_per_user,
            end_all_detached: (detached > 0).then(|| end_all_detached_label(detached)),
        })
    }

    /// Ends sessions `ids` of that account on the server. Blocks.
    pub fn end_server_sessions(
        &self,
        host_id: String,
        ids: Vec<String>,
    ) -> Result<(), MobileError> {
        let (client, shared, _, _) = self.account_for(&host_id)?;
        let ids: Vec<uuid::Uuid> = ids
            .iter()
            .filter_map(|i| uuid::Uuid::parse_str(i).ok())
            .collect();
        self.runtime.block_on(async {
            let ends = ids
                .iter()
                .map(|id| opnterm_sync::end_server_session(&client, &shared, *id));
            let done = tokio::time::timeout(WAIT, futures::future::join_all(ends))
                .await
                .map_err(|_| MobileError::Invalid("The server didn\u{2019}t answer.".into()))?;
            match done.into_iter().find_map(Result::err) {
                Some(e) => Err(MobileError::Invalid(e.user_message())),
                None => Ok(()),
            }
        })
    }
}

type Account = (
    std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
    opnterm_sync::SharedSession,
    Vec<(uuid::Uuid, String)>,
    String,
);

impl Core {
    /// The signed-in account of host `host_id`'s workspace, the names of
    /// that workspace's hosts, and the host's own name.
    fn account_for(&self, host_id: &str) -> Result<Account, MobileError> {
        let uuid = parse_id(host_id)?;
        let data = self.data();
        let ws = Self::host_workspace(&data, uuid)?;
        let names: Vec<(uuid::Uuid, String)> = data
            .snapshot(ws)
            .map(|s| s.hosts.iter().map(|h| (h.id.0, h.name.clone())).collect())
            .unwrap_or_default();
        let this = names
            .iter()
            .find(|(id, _)| *id == uuid)
            .map_or_else(|| "the host".to_string(), |(_, n)| n.clone());
        let (client, shared) = data
            .account_of(ws)
            .and_then(|a| self.servers().live_client(a))
            .ok_or_else(|| {
                MobileError::Invalid("This workspace isn\u{2019}t signed in to its server.".into())
            })?;
        Ok((client, shared, names, this))
    }
}
