// SPDX-License-Identifier: GPL-3.0-or-later
//! Level 2 of server sessions, from the apps: the credentials the server
//! keeps, the tunnels and scheduled snippets it runs with them, and what
//! it collects ([`opnterm_proto::level2`]). Each call gets a fresh access
//! token first, like the others in [`crate::account`].

use opnterm_proto::level2::{
    PublishRequest, RunList, ScheduleList, ScheduleRequest, Scheduled, StoreRequest, StoredList,
    TunnelList, TunnelRequest,
};
use opnterm_proto::{Empty, paths};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::transport::Method;
use crate::{ServerClient, SharedSession, SyncError, Transport, fresh_access};

async fn call<T: Transport, R: DeserializeOwned>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    method: Method,
    path: &str,
    body: Option<&impl Serialize>,
) -> Result<R, SyncError> {
    let body = body
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| SyncError::Protocol(e.to_string()))?;
    let access = fresh_access(client, shared).await?;
    shared.note(client.authed(method, path, body, access.expose()).await)
}

const NO_BODY: Option<&()> = None;

/// Keeps (or replaces) the host's sealed credential on the server.
pub async fn store_credential<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: Uuid,
    req: &StoreRequest,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Put,
        &paths::server_sessions_stored(host),
        Some(req),
    )
    .await?;
    Ok(())
}

/// The Monitoring settings the server needs beyond Collect metrics and the
/// ignore list, as resolved here: what a session start or a credential
/// store sends along (see [`scope_request`] for the whole scope).
pub fn extras_of(m: &opnterm_core::inherit::MonitorScope) -> opnterm_proto::level2::MonitorExtras {
    opnterm_proto::level2::MonitorExtras {
        containers: Some(m.containers),
        job_alerts: Some(m.job_alerts),
        main_mount: Some(m.main_mount.clone().unwrap_or_default()),
        watch_paths: Some(m.watch_paths.clone()),
        // 0 is off on the wire.
        status_check_secs: Some(m.status_check_secs.unwrap_or(0)),
    }
}

/// The ignore list as the server accepts it: entries over its length limit
/// dropped, at most its entry limit kept (the first ones). The server
/// answers 400 to more, which would fail every level 2 start of the host.
pub fn clamp_ignore(list: Vec<String>) -> Vec<String> {
    use opnterm_proto::level2::{MAX_IGNORE_ENTRIES, MAX_IGNORE_LEN};
    list.into_iter()
        .filter(|e| e.len() <= MAX_IGNORE_LEN)
        .take(MAX_IGNORE_ENTRIES)
        .collect()
}

/// What to tell the server about a host's alerts and checks: every
/// Monitoring setting, as resolved here.
pub fn scope_request(
    m: &opnterm_core::inherit::MonitorScope,
) -> opnterm_proto::level2::ScopeRequest {
    opnterm_proto::level2::ScopeRequest {
        metrics: Some(m.metrics),
        ignore_mounts: Some(clamp_ignore(m.ignore_mounts.clone())),
        monitor: extras_of(m),
    }
}

/// Tells the server the host's metrics flag and ignore list (what it alerts
/// on) without sending the credential again. Does nothing when the server
/// keeps nothing for the host.
pub async fn set_scope<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: Uuid,
    req: &opnterm_proto::level2::ScopeRequest,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Put,
        &paths::server_sessions_stored_scope(host),
        Some(req),
    )
    .await?;
    Ok(())
}

/// The credentials the server keeps for this account.
pub async fn stored_credentials<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<StoredList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::SERVER_SESSIONS_STORED,
        NO_BODY,
    )
    .await
}

/// Forgets the host's credential, with its tunnels, schedules and metrics.
pub async fn forget_credential<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::server_sessions_stored(host),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// This account's tunnels on the server.
pub async fn tunnels<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<TunnelList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::SERVER_SESSIONS_TUNNELS,
        NO_BODY,
    )
    .await
}

/// Sets the host's tunnels (an empty list removes them).
pub async fn set_tunnels<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: Uuid,
    req: &TunnelRequest,
) -> Result<TunnelList, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::server_sessions_tunnels(host),
        Some(req),
    )
    .await
}

/// Every account's tunnels (admins).
pub async fn admin_tunnels<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<TunnelList, SyncError> {
    call(client, shared, Method::Get, paths::ADMIN_TUNNELS, NO_BODY).await
}

/// Publishes a tunnel on the server's host, or takes it back (admins).
pub async fn admin_publish_tunnel<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    published: bool,
) -> Result<TunnelList, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::admin_tunnel_publish(id),
        Some(&PublishRequest { published }),
    )
    .await
}

/// This account's scheduled snippets.
pub async fn schedules<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<ScheduleList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::SERVER_SESSIONS_SCHEDULES,
        NO_BODY,
    )
    .await
}

/// Adds a scheduled snippet.
pub async fn add_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &ScheduleRequest,
) -> Result<Scheduled, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        paths::SERVER_SESSIONS_SCHEDULES,
        Some(req),
    )
    .await
}

/// Changes a scheduled snippet.
pub async fn update_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    req: &ScheduleRequest,
) -> Result<Scheduled, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::server_sessions_schedule(id),
        Some(req),
    )
    .await
}

/// Removes a scheduled snippet and its runs.
pub async fn remove_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::server_sessions_schedule(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Runs a scheduled snippet now (in the background on the server).
pub async fn run_schedule_now<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Post,
        &paths::server_sessions_schedule_run(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// A scheduled snippet's last runs, with their output.
pub async fn schedule_runs<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<RunList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        &paths::server_sessions_schedule_runs(id),
        NO_BODY,
    )
    .await
}

/// The server's status card (`GET /v1/status`, new in 0.4.9; an older
/// server answers 404).
pub async fn server_status<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::StatusResponse, SyncError> {
    call(client, shared, Method::Get, paths::STATUS, NO_BODY).await
}

/// The latest status and metrics the server collected for this account's
/// hosts, as JSON (`opnterm_metrics::api::ServerMetrics`; the apps parse
/// it, so this crate needs no metrics types).
pub async fn server_metrics<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<serde_json::Value, SyncError> {
    call(client, shared, Method::Get, paths::METRICS, NO_BODY).await
}

/// A host's samples since `since_ms`, as JSON
/// (`opnterm_metrics::api::MetricsHistory`).
pub async fn server_metrics_history<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: Uuid,
    since_ms: i64,
) -> Result<serde_json::Value, SyncError> {
    let path = format!("{}?since={since_ms}", paths::metrics_history(host));
    call(client, shared, Method::Get, &path, NO_BODY).await
}

#[cfg(test)]
mod clamp_tests {
    use super::clamp_ignore;

    #[test]
    fn the_ignore_list_fits_the_servers_limits() {
        let long = "x".repeat(4097);
        let ok = "y".repeat(4096);
        let list = vec!["/a".to_string(), long, ok.clone()];
        assert_eq!(clamp_ignore(list), ["/a".to_string(), ok]);
        let many: Vec<String> = (0..70).map(|i| format!("/m{i}")).collect();
        let got = clamp_ignore(many.clone());
        assert_eq!(got.len(), 64);
        assert_eq!(got[..], many[..64]);
    }
}
