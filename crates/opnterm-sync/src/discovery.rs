// SPDX-License-Identifier: GPL-3.0-or-later
//! Network discovery on the server, from the web page
//! ([`opnterm_proto::discovery`]): scans the server runs on its own
//! network, the inventory it keeps, scheduled scans, the topology of
//! managed switches, and the admin's switches and log. Each call gets a fresh access token first, like the
//! others in [`crate::level2`].

use opnterm_proto::discovery::{
    Device, DeviceEdit, LogResponse, Network, NetworkDevices, NetworkEdit, NetworkList, ScanEvents,
    ScanList, ScanRequest, ScanStarted, Schedule, ScheduleList, ScheduleRequest, SnmpRequest,
    Status, Switch, SwitchList, SwitchRequest, Topology,
};
use opnterm_proto::server_sessions::AllowRequest;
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

/// What this account may do with discovery here, and the server's
/// networks.
pub async fn status<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Status, SyncError> {
    call(client, shared, Method::Get, paths::DISCOVERY, NO_BODY).await
}

/// Starts a scan.
pub async fn start_scan<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &ScanRequest,
) -> Result<ScanStarted, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        paths::DISCOVERY_SCANS,
        Some(req),
    )
    .await
}

/// Running and recent scans this account can see.
pub async fn scans<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<ScanList, SyncError> {
    call(client, shared, Method::Get, paths::DISCOVERY_SCANS, NO_BODY).await
}

/// What happened in scan `id` since event `after` (0 at first).
pub async fn scan_events<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    after: u64,
) -> Result<ScanEvents, SyncError> {
    let path = format!("{}?after={after}", paths::discovery_scan(id));
    call(client, shared, Method::Get, &path, NO_BODY).await
}

/// Stops scan `id`.
pub async fn stop_scan<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::discovery_scan(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Asks the finished scan `id`'s devices and the router over SNMP, with
/// `community` (used once, never stored). The scan runs again until the
/// questions are done: follow it as before.
pub async fn ask_snmp<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    community: &str,
) -> Result<(), SyncError> {
    let body = SnmpRequest {
        snmp_community: community.to_string(),
    };
    let _: Empty = call(
        client,
        shared,
        Method::Post,
        &paths::discovery_scan_snmp(id),
        Some(&body),
    )
    .await?;
    Ok(())
}

/// The remembered networks this account can see, newest first.
pub async fn networks<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<NetworkList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::DISCOVERY_NETWORKS,
        NO_BODY,
    )
    .await
}

/// A remembered network and its devices.
pub async fn network<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: i64,
) -> Result<NetworkDevices, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        &paths::discovery_network(id),
        NO_BODY,
    )
    .await
}

/// Names network `id` (`None` clears the name).
pub async fn rename_network<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: i64,
    name: Option<String>,
) -> Result<Network, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::discovery_network(id),
        Some(&NetworkEdit { name }),
    )
    .await
}

/// Forgets network `id` and its devices.
pub async fn forget_network<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: i64,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::discovery_network(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Sets the person's own name, type and notes for a device.
pub async fn edit_device<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    network: i64,
    key: &str,
    edit: &DeviceEdit,
) -> Result<Device, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::discovery_device(network, key),
        Some(edit),
    )
    .await
}

/// Forgets a device of a network.
pub async fn forget_device<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    network: i64,
    key: &str,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::discovery_device(network, key),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Has the server send the device a Wake-on-LAN packet.
pub async fn wake_device<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    network: i64,
    key: &str,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Post,
        &paths::discovery_device_wake(network, key),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// The scheduled scans this account can see.
pub async fn schedules<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<ScheduleList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::DISCOVERY_SCHEDULES,
        NO_BODY,
    )
    .await
}

/// Adds a scheduled scan.
pub async fn add_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &ScheduleRequest,
) -> Result<Schedule, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        paths::DISCOVERY_SCHEDULES,
        Some(req),
    )
    .await
}

/// Changes scheduled scan `id`.
pub async fn update_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    req: &ScheduleRequest,
) -> Result<Schedule, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::discovery_schedule(id),
        Some(req),
    )
    .await
}

/// Removes scheduled scan `id`.
pub async fn remove_schedule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::discovery_schedule(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Allows (or stops allowing) account `user` to use discovery (admins).
pub async fn admin_set_allowed<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    user: Uuid,
    allowed: bool,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Put,
        &paths::admin_user_discovery(user),
        Some(&AllowRequest { allowed }),
    )
    .await?;
    Ok(())
}

/// The newest scans on the server: who scanned what, when (admins).
pub async fn admin_log<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<LogResponse, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::ADMIN_DISCOVERY_LOG,
        NO_BODY,
    )
    .await
}

/// The managed switches the server polls.
pub async fn switches<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<SwitchList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::DISCOVERY_SWITCHES,
        NO_BODY,
    )
    .await
}

/// Adds a switch (admins); the server polls it.
pub async fn add_switch<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &SwitchRequest,
) -> Result<Switch, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        paths::DISCOVERY_SWITCHES,
        Some(req),
    )
    .await
}

/// Changes switch `id` (admins); empty secrets keep the saved ones.
pub async fn update_switch<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    req: &SwitchRequest,
) -> Result<Switch, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        &paths::discovery_switch(id),
        Some(req),
    )
    .await
}

/// Removes switch `id` (admins).
pub async fn remove_switch<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(
        client,
        shared,
        Method::Delete,
        &paths::discovery_switch(id),
        NO_BODY,
    )
    .await?;
    Ok(())
}

/// Polls switch `id` now and waits for it (admins).
pub async fn poll_switch<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<Switch, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        &paths::discovery_switch_poll(id),
        Some(&serde_json::json!({})),
    )
    .await
}

/// The switches, their links and what is on each port.
pub async fn topology<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Topology, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::DISCOVERY_TOPOLOGY,
        NO_BODY,
    )
    .await
}
