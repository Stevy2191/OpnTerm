// SPDX-License-Identifier: AGPL-3.0-or-later
//! Connecting to a host of a workspace the server was handed, for the work
//! it does with nobody attached: tunnels, monitoring and scheduled
//! snippets. The same checks as a session ([`super::live::route`]): the
//! account may use server sessions, and the relay's rules allow the first
//! hop.

use std::sync::Arc;

use opnterm_core::hub_target::{TargetUse, target_for};
use opnterm_core::model::Host;
use opnterm_proto::ErrorCode;
use opnterm_proto::server_sessions::{Kind, Protocol, Size, Target};
use opnterm_ssh::client::SshClient;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::connect::{self, Failure, OPEN_TIMEOUT};
use super::whose::Whose;
use crate::api::State;
use crate::error::AppError;
use crate::hub::open;

/// How often a loop of this work wakes: `normal`, or in debug builds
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

/// Why work on a host that is gone stopped.
pub(crate) const HOST_DELETED: &str = "Its host was deleted.";

/// Why the work could not connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkError {
    /// The host was deleted.
    Deleted,
    /// The server won't (a login it can't use, not allowed, an address its
    /// rules refuse): nothing to try again until that changes.
    Refused(String),
    /// The host answered badly, or could not be reached.
    Host(Failure),
}

impl WorkError {
    pub(crate) fn text(&self) -> String {
        match self {
            WorkError::Deleted => HOST_DELETED.into(),
            WorkError::Refused(m) => m.clone(),
            WorkError::Host(Failure::HostKeyUnknown { .. } | Failure::HostKeyChanged { .. }) => {
                use crate::notify::{HOST_KEY, HOST_KEY_NEXT};
                format!("{HOST_KEY}. {HOST_KEY_NEXT}")
            }
            WorkError::Host(Failure::SignIn(m) | Failure::Refused(m) | Failure::Failed(m)) => {
                m.clone()
            }
        }
    }

    /// A key nobody trusted yet stopped it: [`ssh`] sent the notice.
    pub(crate) fn host_key(&self) -> bool {
        matches!(
            self,
            WorkError::Host(Failure::HostKeyUnknown { .. } | Failure::HostKeyChanged { .. })
        )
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

/// How a host is reached and signed in to, as a hash: another one means
/// that a connection made before is not to be used any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark([u8; 32]);

/// A host as its workspace has it now.
pub(crate) struct Ready {
    pub target: Target,
    pub mark: Mark,
    host: Host,
}

/// Works out how to reach `host` for the work of `whose`.
pub(crate) async fn ready(state: &State, whose: &Whose, host: Uuid) -> Result<Ready, WorkError> {
    if !super::whose::permitted(state, whose)
        .await
        .map_err(refused)?
    {
        return Err(WorkError::Refused(
            "server sessions are not on for your account on this server".into(),
        ));
    }
    let (w, h) = match open::host_of(state, whose, host).await {
        Ok(found) => found,
        Err(e @ AppError::Api(ErrorCode::NotFound, _)) => {
            return Err(match open::deleted(state, whose, host).await {
                Ok(true) => WorkError::Deleted,
                _ => refused(e),
            });
        }
        Err(e) => return Err(refused(e)),
    };
    let target =
        target_for(&h, &w.snap, &w.workspace, TargetUse::Unattended).map_err(WorkError::Refused)?;
    let json =
        Zeroizing::new(serde_json::to_vec(&target).map_err(|e| refused(AppError::internal(e)))?);
    Ok(Ready {
        mark: Mark(Sha256::digest(&*json).into()),
        target,
        host: h,
    })
}

/// An SSH connection to `host` for the work of `whose`, signed in with its own
/// login (which is dropped once signed in). A host key nobody trusted yet
/// ends it, with one notice until it is trusted.
pub(crate) async fn ssh(
    state: &State,
    whose: &Whose,
    host: Uuid,
) -> Result<(Arc<SshClient>, Mark), WorkError> {
    let ready = ready(state, whose, host).await?;
    ssh_to(state, whose, ready).await
}

/// [`ssh`] to a host already worked out.
pub(crate) async fn ssh_to(
    state: &State,
    whose: &Whose,
    ready: Ready,
) -> Result<(Arc<SshClient>, Mark), WorkError> {
    let Ready { target, mark, host } = ready;
    if target.protocol != Protocol::Ssh {
        return Err(WorkError::Refused("this needs an SSH host".into()));
    }
    let addrs = super::live::route(state, whose, host.id.0, &target)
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
    .map_err(WorkError::Host);
    match &opened {
        Err(e) if e.host_key() => crate::notify::host_key(state, whose, &host, false).await,
        Ok(_) => crate::notify::host_key(state, whose, &host, true).await,
        Err(_) => {}
    }
    let client = opened?
        .ssh
        .ok_or_else(|| WorkError::Refused("this needs an SSH host".into()))?;
    Ok((client, mark))
}
