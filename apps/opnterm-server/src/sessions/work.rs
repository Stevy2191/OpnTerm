// SPDX-License-Identifier: AGPL-3.0-or-later
//! Connecting to a host with its kept credential (level 2), for the work
//! the server does with nobody attached: tunnels, monitoring and scheduled
//! snippets. The same checks as a session ([`super::live::route`]): the
//! account may use level 2, and the relay's rules allow the first hop.

use std::sync::Arc;

use opnterm_proto::server_sessions::{Kind, Level, Protocol, Size};
use opnterm_ssh::client::SshClient;
use uuid::Uuid;

use super::connect::{self, Failure, OPEN_TIMEOUT};
use crate::api::State;
use crate::error::AppError;

/// How often a level 2 loop wakes: `normal`, or in debug builds
/// `OPNTERM_TEST_LEVEL2_TICK_SECS` (tests).
pub(crate) fn tick(normal: std::time::Duration) -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(s) = std::env::var("OPNTERM_TEST_LEVEL2_TICK_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
    {
        return std::time::Duration::from_secs(s);
    }
    normal
}

/// Why the work could not connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkError {
    /// The server won't (no credential kept, not allowed, an address its
    /// rules refuse): nothing to try again until that changes.
    Refused(String),
    /// The host answered badly, or could not be reached.
    Host(Failure),
}

impl WorkError {
    pub(crate) fn text(&self) -> String {
        match self {
            WorkError::Refused(m) => m.clone(),
            WorkError::Host(Failure::HostKeyUnknown { .. }) => {
                "the host key is not trusted yet: connect once from an app".into()
            }
            WorkError::Host(Failure::HostKeyChanged { .. }) => "the host key changed".into(),
            WorkError::Host(Failure::SignIn(m) | Failure::Failed(m)) => m.clone(),
        }
    }
}

pub(crate) fn refused(e: AppError) -> WorkError {
    WorkError::Refused(match e {
        AppError::Api(_, m) => m.to_string(),
        AppError::Told(_, m) => m,
        AppError::Internal(_) => "the server could not read what it keeps".into(),
        e => e.to_string(),
    })
}

/// An SSH connection to `host` of account `uid`, signed in with the kept
/// credential (which is dropped once signed in).
pub(crate) async fn ssh(state: &State, uid: &str, host: Uuid) -> Result<Arc<SshClient>, WorkError> {
    let target = super::stored::open(state, uid, host)
        .await
        .map_err(refused)?;
    if target.protocol != Protocol::Ssh {
        return Err(WorkError::Refused("this needs an SSH host".into()));
    }
    let addrs = super::live::route(state, uid, host, Some(Level::Stored), &target)
        .await
        .map_err(refused)?;
    let opened = tokio::time::timeout(
        OPEN_TIMEOUT,
        connect::open(
            target,
            &addrs,
            Kind::Files,
            Size { cols: 80, rows: 24 },
            None,
        ),
    )
    .await
    .unwrap_or_else(|_| Err(Failure::Failed("connecting took too long".into())))
    .map_err(WorkError::Host)?;
    opened
        .ssh
        .ok_or_else(|| WorkError::Refused("this needs an SSH host".into()))
}
