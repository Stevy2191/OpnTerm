// SPDX-License-Identifier: GPL-3.0-or-later
//! Starting a session on the server for a host opted in to server
//! sessions, shared by the apps and the browser.
//!
//! The rule (Q8): the apps never depend on the server to connect. Anything
//! that keeps the server from running the session (it can't be reached,
//! server sessions are off or not allowed, the workspace is not handed over
//! to it yet, the host needs something only this device has, an address it
//! may not connect to) is
//! [`StartError::Unavailable`], and the caller connects directly instead,
//! saying why ([`fallback_note`]). Only the host itself answering badly
//! (a host key to check, signing in failing) is reported as such.
//!
//! A session starts by its host's id: the server reads the address and
//! login from the workspace it was handed (#131), as last synced.

pub use opnterm_core::hub_target::{algorithm_names, known_keys};
use opnterm_proto::level2::{MonitorExtras, StoreRequest};
use opnterm_proto::server_sessions::{
    Kind, Level, Running, Size, StartRequest, StartResponse, Status, Target,
};
use uuid::Uuid;

use crate::{ServerClient, SharedSession, SyncError, Transport, pin};

/// Why a session did not start on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// The server can't run it now (see the module docs): connect
    /// directly instead.
    Unavailable(String),
    /// The host showed a key that is not trusted yet: ask, as when
    /// connecting directly, then start again with the key trusted.
    HostKeyUnknown {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        other_key_types: Vec<String>,
    },
    /// The host showed another key than the trusted one.
    HostKeyChanged {
        host: String,
        port: u16,
        expected: String,
        got: String,
    },
    /// The server reached the host, but connecting or signing in failed.
    Failed(String),
    /// The account (or the server) runs as many sessions as allowed: end
    /// one first (#116). The tab doesn't connect directly instead.
    AtLimit(String),
}

/// What to start.
#[derive(Debug, Clone)]
pub struct Start {
    /// The host's id in the vault.
    pub host: Uuid,
    /// This device starts none of the host's port forwards for it (see
    /// `StartRequest::no_forwards`).
    pub no_forwards: bool,
    pub kind: Kind,
    pub size: Option<Size>,
    pub command: Option<String>,
    /// An approved request for this start, when a rule holds it (#110).
    pub approval: Option<Uuid>,
}

/// Why the server can't run it. For a host it can't connect to by itself
/// (`Forbidden`), or doesn't have yet (`NotFound`), its own words say which.
fn unavailable(e: SyncError) -> StartError {
    use opnterm_proto::ErrorCode::{Forbidden, NotFound};
    StartError::Unavailable(match &e {
        SyncError::Api(a) if matches!(a.code, Forbidden | NotFound) => {
            crate::server_text(&a.message)
        }
        _ => e.user_message(),
    })
}

/// Starts the session.
pub async fn start<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    s: Start,
) -> Result<Running, StartError> {
    let req = StartRequest {
        host: Some(s.host),
        no_forwards: s.no_forwards,
        handoff: None,
        stored: None,
        kind: s.kind,
        size: s.size,
        command: s.command,
        approval: s.approval,
    };
    match crate::start_server_session(client, shared, &req).await {
        Ok(StartResponse::Started { session }) => Ok(session),
        Ok(StartResponse::HostKeyUnknown {
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        }) => Err(StartError::HostKeyUnknown {
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        }),
        Ok(StartResponse::HostKeyChanged {
            host,
            port,
            expected,
            got,
        }) => Err(StartError::HostKeyChanged {
            host,
            port,
            expected,
            got,
        }),
        Ok(StartResponse::Failed { message }) => Err(StartError::Failed(message)),
        Err(e) if e.code() == Some(opnterm_proto::ErrorCode::ServerSessionsBusy) => {
            Err(StartError::AtLimit(e.user_message()))
        }
        Err(e) => Err(unavailable(e)),
    }
}

/// Keeps the host's credential on the server (level 2) without starting a
/// session, so the server can check the host ("Let the server check these
/// hosts" on the Dashboard). Errors are ready to show.
#[allow(clippy::too_many_arguments)]
pub async fn keep<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    pinned: Option<&[u8; 32]>,
    user: Uuid,
    host: Uuid,
    target: &Target,
    metrics: bool,
    ignore_mounts: Vec<String>,
    monitor: MonitorExtras,
) -> Result<(), String> {
    let status = crate::server_sessions(client, shared)
        .await
        .map_err(|e| e.user_message())?;
    if effective_level(&status, Level::Stored) != Some(Level::Stored) {
        return Err("The server does not keep credentials for your account.".into());
    }
    let bundle = pin::seal_for(
        pinned,
        status.key.as_ref().map(|k| k.as_bytes()),
        user,
        host,
        Level::Stored,
        crate::unix_now() as i64,
        target,
    )
    .map_err(|e| match e {
        SyncError::SessionsKey(p) => p.user_message(),
        e => e.user_message(),
    })?;
    crate::store_credential(
        client,
        shared,
        host,
        &StoreRequest {
            bundle,
            metrics,
            ignore_mounts: Some(crate::level2::clamp_ignore(ignore_mounts)),
            monitor,
        },
    )
    .await
    .map_err(|e| e.user_message())
}

/// The level a start uses: the host's, or level 1 for a level 2 host while
/// the server keeps no credentials. `None`: not on for this account.
pub fn effective_level(status: &Status, wanted: Level) -> Option<Level> {
    if !status.allowed {
        return None;
    }
    match wanted {
        Level::Stored if status.stored => Some(Level::Stored),
        _ if status.per_session => Some(Level::PerSession),
        _ => None,
    }
}

/// What the terminal says when a host set to run on the server connects
/// directly instead.
pub fn fallback_note(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    format!(
        "The server can\u{2019}t run this session ({why}), so it runs from this device and \
         ends when you close it."
    )
}

/// The line written into a terminal when its session on the server ended.
pub fn ended_line(reason: &str) -> String {
    let reason = reason.trim().trim_end_matches('.');
    format!("\r\n\x1b[2m[The session on the server ended: {reason}.]\x1b[0m\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::algorithms::AlgorithmPolicy;
    use opnterm_core::repo::KnownHostEntry;

    #[test]
    fn notes_and_names() {
        assert_eq!(
            fallback_note("the server could not be reached."),
            "The server can\u{2019}t run this session (the server could not be reached), so \
             it runs from this device and ends when you close it."
        );
        let names = algorithm_names(&AlgorithmPolicy::modern());
        assert!(names.contains(&"Ed25519".to_string()), "{names:?}");
        assert!(!names.contains(&"SshDss".to_string()));
        let k = known_keys(&[KnownHostEntry {
            host: "h".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:x".into(),
        }]);
        assert_eq!(k[0].fingerprint_sha256, "SHA256:x");
        assert!(ended_line("the shell exited").contains("ended: the shell exited."));
    }
}
