// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Shared wire types for the OpnTerm sync server API (client and server).

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

/// 2: items are filed by workspace and sealed with its key (#131).
/// 3: workspaces can be shared, and are then synced apart from the account.
pub const API_VERSION: u32 = 4;
/// Sent by the client on every /v1 request except GET /v1/info.
pub const API_VERSION_HEADER: &str = "OpnTerm-Api";

pub mod approvals;
pub mod discovery;
pub mod history;
pub mod hub;
pub mod level2;
pub mod notify;
pub mod server_sessions;
pub mod sharing;

pub mod paths {
    /// `GET`, signed in: the account's server workspaces and whether they
    /// moved to keys of their own ([`crate::hub::WorkspaceList`]).
    /// `PUT /v1/workspaces/{id}` with a [`crate::hub::RegisterRequest`]
    /// hands one's key over; `POST /v1/workspaces/{id}/done` ends its move
    /// ([`crate::hub::DoneResponse`]); `DELETE /v1/workspaces/{id}` removes
    /// it with its items.
    pub const WORKSPACES: &str = "/v1/workspaces";
    /// `GET`: the shared workspaces the caller is in, invitations to the
    /// caller, and workspaces no longer theirs
    /// ([`crate::sharing::SharedList`]). A shared workspace's items,
    /// members, invites, key and log are under [`WORKSPACES`]`/{id}/`.
    pub const SHARED: &str = "/v1/shared";
    /// `POST /v1/invitations/{id}/accept` and `.../decline`.
    pub const INVITATIONS: &str = "/v1/invitations";
    /// `GET` and `POST /v1/hosts/{id}/shares`: who else may use one host
    /// ([`crate::sharing::HostShareList`]).
    pub const HOSTS: &str = "/v1/hosts";
    /// `DELETE /v1/host-shares/{id}`: ends one, by an Owner or by who has it.
    pub const HOST_SHARES: &str = "/v1/host-shares";
    /// Admins: [`crate::sharing::OrphanList`]; `POST .../{id}` names an
    /// Owner.
    pub const ADMIN_ORPHANS: &str = "/v1/admin/orphans";
    pub const INFO: &str = "/v1/info";
    pub const PRELOGIN: &str = "/v1/prelogin";
    pub const REGISTER: &str = "/v1/register";
    pub const LOGIN: &str = "/v1/login";
    pub const LOGIN_TOTP: &str = "/v1/login/totp";
    /// `POST`, with a [`crate::AccountSetupRequest`]: the first sign-in of
    /// an account the installer made, with its temporary password, sets
    /// the master password and makes the vault.
    pub const LOGIN_ACCOUNT_SETUP: &str = "/v1/login/account-setup";
    /// `PUT`, signed in, with a [`crate::UsernameRequest`]: changes the
    /// account's user name.
    pub const ACCOUNT_USERNAME: &str = "/v1/account/username";
    /// `POST` `{}`: a [`crate::PasskeyLoginOptions`] for signing in with a
    /// passkey (#70). Servers before 0.4.4 answer 404.
    pub const LOGIN_PASSKEY_START: &str = "/v1/login/passkey/start";
    /// `POST`, with a [`crate::PasskeyLoginRequest`]: the passkey's answer;
    /// a [`crate::LoginResponse`] like any sign-in.
    pub const LOGIN_PASSKEY: &str = "/v1/login/passkey";
    /// `GET`, signed in: the account's sign-in passkeys
    /// ([`crate::PasskeysResponse`]); `POST` with a
    /// [`crate::PasskeyAddRequest`] adds one.
    pub const ACCOUNT_PASSKEYS: &str = "/v1/account/passkeys";
    /// `POST` `{}`, signed in: a [`crate::PasskeyCreateOptions`] for a new
    /// sign-in passkey. Removing one is `DELETE /v1/account/passkeys/{id}`.
    pub const ACCOUNT_PASSKEYS_START: &str = "/v1/account/passkeys/start";
    /// `POST` `{}`, signed in: a [`crate::PasskeyLoginOptions`] for a
    /// sign-in passkey's answer that sets up or uses this device's passkey
    /// unlock (#91). Servers before 0.4.6 answer 404.
    pub const DEVICE_UNLOCK_START: &str = "/v1/account/device-unlocks/start";
    /// `POST`, signed in, with a [`crate::DeviceUnlockEnrollRequest`]: sets
    /// up passkey unlock on this device ([`crate::DeviceUnlockSecret`]).
    /// `POST /v1/account/device-unlocks/{id}/open` with a
    /// [`crate::DeviceUnlockOpenRequest`] gives the server's part again;
    /// `DELETE /v1/account/device-unlocks/{id}` removes it.
    pub const DEVICE_UNLOCKS: &str = "/v1/account/device-unlocks";
    /// Unlock with the account (opt-in, when an admin allows it): `GET`
    /// gives an [`crate::AccountUnlockStatus`]; `POST` with an
    /// [`crate::AccountUnlockEnrollRequest`] turns it on; `DELETE` turns it
    /// off. Servers before 0.4.6 answer 404.
    pub const ACCOUNT_UNLOCK: &str = "/v1/account/account-unlock";
    /// `POST` with an [`crate::AccountUnlockOpenRequest`] (a sign-in
    /// passkey's answer to a [`DEVICE_UNLOCK_START`] challenge): the
    /// account's [`crate::AccountUnlockSecret`], on the lock screen.
    pub const ACCOUNT_UNLOCK_OPEN: &str = "/v1/account/account-unlock/open";
    pub const TOKEN_REFRESH: &str = "/v1/token/refresh";
    /// `POST`, signed in (the web page), with a [`crate::RememberRequest`]:
    /// the server sets an `HttpOnly` cookie that resumes this session after
    /// a reload.
    pub const TOKEN_REMEMBER: &str = "/v1/token/remember";
    /// `POST`, with that cookie: [`crate::Tokens`] for its session, and the
    /// cookie rotated. The cookie is only sent here.
    pub const TOKEN_RESUME: &str = "/v1/token/resume";
    pub const LOGOUT: &str = "/v1/logout";
    pub const ACCOUNT_VAULT: &str = "/v1/account/vault";
    pub const ACCOUNT_PASSWORD: &str = "/v1/account/password";
    /// `PUT`: what the server needs to check a recovery key later
    /// ([`crate::RecoveryEnrollRequest`]).
    pub const ACCOUNT_RECOVERY: &str = "/v1/account/recovery";
    /// `POST`, before sign-in: the account key sealed by the recovery key.
    pub const RECOVERY_START: &str = "/v1/recovery/start";
    /// `POST`, before sign-in: a new master password, with the recovery key.
    pub const RECOVERY_RESET: &str = "/v1/recovery/reset";
    /// `POST` before sign-in: ask the server's admins to restore access
    /// ([`crate::RecoveryStartRequest`]; the answer never says whether
    /// anything happened).
    pub const RECOVERY_REQUEST: &str = "/v1/recovery/request";
    /// `GET`/`PUT`: admin recovery for the signed-in account
    /// ([`crate::AccountAdminRecovery`], [`crate::AdminEscrowRequest`]).
    pub const ACCOUNT_ADMIN_RECOVERY: &str = "/v1/account/admin-recovery";
    /// `GET` (admins): [`crate::AdminRecoveryStatus`].
    pub const ADMIN_RECOVERY: &str = "/v1/admin/recovery";
    /// `PUT` (admins): the admin's own identity ([`crate::AdminIdentityKeys`]).
    pub const ADMIN_RECOVERY_IDENTITY: &str = "/v1/admin/recovery/identity";
    /// `POST` (admins): turn admin recovery on ([`crate::AdminRecoveryEnable`]).
    pub const ADMIN_RECOVERY_ENABLE: &str = "/v1/admin/recovery/enable";
    /// `POST` (admins): turn it off ([`crate::AdminRecoveryDisable`]).
    pub const ADMIN_RECOVERY_DISABLE: &str = "/v1/admin/recovery/disable";
    /// `POST` (admins holding the key): give it to another admin
    /// ([`crate::AdminRecoveryGrant`]).
    pub const ADMIN_RECOVERY_GRANT: &str = "/v1/admin/recovery/grant";
    pub const TOTP_SETUP: &str = "/v1/account/totp/setup";
    pub const TOTP_CONFIRM: &str = "/v1/account/totp/confirm";
    pub const TOTP_DISABLE: &str = "/v1/account/totp/disable";
    /// `GET`/`PUT` the signed-in person's web page settings.
    pub const ACCOUNT_PREFERENCES: &str = "/v1/account/preferences";
    /// `GET`: the server's version and, when the admin turned the check on,
    /// the latest release ([`crate::UpdateStatus`]).
    pub const ADMIN_UPDATE: &str = "/v1/admin/update";
    /// `POST`: ask the host's updater to move the server to a newer release
    /// ([`crate::UpdateRequest`]).
    pub const ADMIN_UPDATE_RUN: &str = "/v1/admin/update/run";
    /// POST (admins): go back to before the last update
    /// ([`crate::UpdateRequest`] names the version offered).
    pub const ADMIN_UPDATE_ROLLBACK: &str = "/v1/admin/update/rollback";
    pub const ADMIN_SETTINGS: &str = "/v1/admin/settings";
    pub const ADMIN_INVITES: &str = "/v1/admin/invites";
    pub const ADMIN_USERS: &str = "/v1/admin/users";
    pub const HEALTHZ: &str = "/healthz";
    pub const SETUP_PAGE: &str = "/setup/";
    pub const INVITE_PAGE: &str = "/invite/";
    /// `GET` pulls items (`?since=&limit=`, see `PullQuery`), `POST` pushes them.
    pub const SYNC_ITEMS: &str = "/v1/sync/items";
    /// `GET` the backup status, `PUT` new backup settings (admins).
    pub const ADMIN_BACKUP: &str = "/v1/admin/backup";
    /// `POST`: start a backup now.
    pub const ADMIN_BACKUP_RUN: &str = "/v1/admin/backup/run";
    /// `POST`: create a new backup key (shown once).
    pub const ADMIN_BACKUP_KEY: &str = "/v1/admin/backup/key";
    /// `POST`: connect to an SFTP server and return its host key.
    pub const ADMIN_BACKUP_PROBE: &str = "/v1/admin/backup/probe";
    /// `POST`: a one-time ticket for one relayed connection (see [`super::relay`]).
    pub const RELAY_TICKET: &str = "/v1/relay/ticket";
    /// `GET` with `?ticket=`: the WebSocket that carries the connection. It
    /// needs no `OpnTerm-Api` header (browsers can't set one); the ticket
    /// was asked for with it.
    pub const RELAY: &str = "/v1/relay";
    /// `GET`: the newest relayed connections (admins).
    pub const ADMIN_RELAY_LOG: &str = "/v1/admin/relay-log";
    /// `GET`: what this account may do with server sessions
    /// ([`super::server_sessions::Status`]).
    pub const SERVER_SESSIONS: &str = "/v1/server-sessions";
    /// `GET`: the newest server-session events (admins).
    pub const ADMIN_SERVER_SESSIONS_LOG: &str = "/v1/admin/server-sessions-log";
    /// `POST` a [`super::server_sessions::StartRequest`]: start a session.
    pub const SERVER_SESSIONS_START: &str = "/v1/server-sessions/start";
    /// Running a script on a PowerShell host (POST).
    pub const SERVER_SESSIONS_SCRIPT: &str = "/v1/server-sessions/script";
    /// `GET`: this account's sessions running on the server.
    pub const SERVER_SESSIONS_RUNNING: &str = "/v1/server-sessions/running";
    /// `GET` with `?ticket=`: the WebSocket of one attachment. Like
    /// [`RELAY`], it needs no `OpnTerm-Api` header.
    pub const SERVER_SESSIONS_ATTACH: &str = "/v1/server-sessions/attach";
    /// `GET`: this account's tunnels on the server.
    pub const SERVER_SESSIONS_TUNNELS: &str = "/v1/server-sessions/tunnels";
    /// `GET` the account's scheduled snippets; `POST` a new one.
    pub const SERVER_SESSIONS_SCHEDULES: &str = "/v1/server-sessions/schedules";
    /// `GET`: the runs of every one of the account's scheduled snippets,
    /// newest first, without output ([`super::level2::ScheduledRunList`]).
    pub const SERVER_SESSIONS_RUNS: &str = "/v1/server-sessions/runs";
    /// `GET` a page of the account's run history ([`super::history::Page`]);
    /// `DELETE` all of it. `PUT`/`DELETE` one entry at `/v1/history/{id}`.
    pub const HISTORY: &str = "/v1/history";
    /// A user's notices (#111).
    pub const NOTICES: &str = "/v1/notices";
    /// A user's own push choices (#111).
    pub const NOTIFY_SETTINGS: &str = "/v1/notify/settings";
    /// Sends a test notification to the caller (#111).
    pub const NOTIFY_TEST: &str = "/v1/notify/test";
    /// The admin's ntfy settings (#111).
    pub const ADMIN_PUSH: &str = "/v1/admin/push";
    /// `GET`/`PUT` the caller's identity key pair (#110).
    pub const IDENTITY: &str = "/v1/identity";
    /// `GET` the server's rules and the caller's own; `PUT`/`DELETE` one at
    /// `/v1/approvals/rules/{id}`; `GET .../{id}/approvers` (#110).
    pub const APPROVAL_RULES: &str = "/v1/approvals/rules";
    /// `PUT` the order of the server's rules or the caller's own.
    pub const APPROVAL_RULES_ORDER: &str = "/v1/approvals/rules/order";
    /// `GET` everyone, to pick approvers (admins).
    pub const APPROVAL_PEOPLE: &str = "/v1/approvals/people";
    /// `GET` the list, `POST` a new one; `POST .../{id}/vote`, `.../cancel`,
    /// `.../done` (#110).
    pub const APPROVAL_REQUESTS: &str = "/v1/approvals/requests";
    /// `PUT` the rules that hold a host, at `/v1/approvals/held/{host}`.
    pub const APPROVAL_HELD: &str = "/v1/approvals/held";
    /// `GET` the newest rule changes (admins; #110).
    pub const ADMIN_APPROVALS_LOG: &str = "/v1/admin/approvals/log";
    /// `GET`: every account's tunnels (admins).
    pub const ADMIN_TUNNELS: &str = "/v1/admin/tunnels";
    /// `GET`: the latest status and metrics the server collected, with
    /// what needs attention (`opnterm_metrics::api::ServerMetrics`).
    pub const METRICS: &str = "/v1/metrics";
    /// `GET`: the server's status card ([`super::StatusResponse`]).
    pub const STATUS: &str = "/v1/status";

    /// `GET`: discovery on this server ([`super::discovery::Status`]).
    pub const DISCOVERY: &str = "/v1/discovery";
    /// `GET` the switches ([`super::discovery::SwitchList`]); `POST` a
    /// [`super::discovery::SwitchRequest`] (admins).
    pub const DISCOVERY_SWITCHES: &str = "/v1/discovery/switches";
    /// `GET`: the [`super::discovery::Topology`].
    pub const DISCOVERY_TOPOLOGY: &str = "/v1/discovery/topology";
    /// `GET` recent scans; `POST` a [`super::discovery::ScanRequest`].
    pub const DISCOVERY_SCANS: &str = "/v1/discovery/scans";
    /// `GET`: the remembered networks.
    pub const DISCOVERY_NETWORKS: &str = "/v1/discovery/networks";
    /// `GET` the scheduled scans; `POST` a new one.
    pub const DISCOVERY_SCHEDULES: &str = "/v1/discovery/schedules";
    /// `GET`: who scanned what (admins).
    pub const ADMIN_DISCOVERY_LOG: &str = "/v1/admin/discovery/log";

    /// `GET ?after=N` a scan's events; `DELETE`: stop it.
    pub fn discovery_scan(id: impl std::fmt::Display) -> String {
        format!("/v1/discovery/scans/{id}")
    }

    /// `POST` a [`super::discovery::SnmpRequest`]: ask the finished scan's
    /// devices and router over SNMP.
    pub fn discovery_scan_snmp(id: impl std::fmt::Display) -> String {
        format!("/v1/discovery/scans/{id}/snmp")
    }

    /// `GET` its devices; `PUT` a name; `DELETE`: forget it.
    pub fn discovery_network(id: i64) -> String {
        format!("/v1/discovery/networks/{id}")
    }

    /// `PUT` a [`super::discovery::DeviceEdit`]; `DELETE`: forget it.
    pub fn discovery_device(network: i64, key: &str) -> String {
        let key: String = key
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect();
        format!("/v1/discovery/networks/{network}/devices/{key}")
    }

    /// `POST` (no body): Wake-on-LAN for the device, sent by the server.
    pub fn discovery_device_wake(network: i64, key: &str) -> String {
        format!("{}/wake", discovery_device(network, key))
    }

    /// `PUT` a [`super::discovery::SwitchRequest`]; `DELETE` it (admins).
    pub fn discovery_switch(id: impl std::fmt::Display) -> String {
        format!("/v1/discovery/switches/{id}")
    }

    /// `POST`: polls the switch now (admins).
    pub fn discovery_switch_poll(id: impl std::fmt::Display) -> String {
        format!("/v1/discovery/switches/{id}/poll")
    }

    /// `PUT` a [`super::discovery::ScheduleRequest`]; `DELETE` it.
    pub fn discovery_schedule(id: impl std::fmt::Display) -> String {
        format!("/v1/discovery/schedules/{id}")
    }

    /// `PUT` a [`super::server_sessions::AllowRequest`] (admins).
    pub fn admin_user_discovery(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/users/{id}/discovery")
    }

    /// `PUT` a [`super::level2::TunnelRequest`]: the host's tunnels.
    pub fn server_sessions_tunnels(host: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/tunnels/{host}")
    }

    /// `PUT` a [`super::level2::ScheduleRequest`], or `DELETE`.
    pub fn server_sessions_schedule(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/schedules/{id}")
    }

    /// `POST`: run a scheduled snippet now.
    pub fn server_sessions_schedule_run(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/schedules/{id}/run")
    }

    /// `GET`: a scheduled snippet's last runs.
    pub fn server_sessions_schedule_runs(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/schedules/{id}/runs")
    }

    /// `PUT` a [`super::level2::PublishRequest`] (admins).
    pub fn admin_tunnel_publish(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/tunnels/{id}/publish")
    }

    /// `GET` with `?since=` (Unix ms): a host's samples, oldest first.
    pub fn metrics_history(host: impl std::fmt::Display) -> String {
        format!("/v1/metrics/{host}")
    }

    /// `DELETE`: end a running session.
    pub fn server_session(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/running/{id}")
    }

    /// `POST` a [`super::server_sessions::TicketRequest`]: a ticket to
    /// attach to a running session.
    pub fn server_session_ticket(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/running/{id}/ticket")
    }

    /// `POST` a [`super::server_sessions::ExecRequest`]: run one command
    /// on a running session's SSH connection (the tmux browser).
    pub fn server_session_exec(id: impl std::fmt::Display) -> String {
        format!("/v1/server-sessions/running/{id}/exec")
    }

    /// `PUT` [`super::server_sessions::AllowRequest`]: let an account use
    /// server sessions (admins).
    pub fn admin_user_server_sessions(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/users/{id}/server-sessions")
    }

    pub fn admin_user_disable(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/users/{id}/disable")
    }

    /// `POST`: turns the account's two-factor off and signs it out everywhere.
    pub fn admin_user_reset_two_factor(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/users/{id}/reset-2fa")
    }
}

/// Binary field, serialized as URL-safe base64 without padding.
/// `Debug` prints only the length, never the contents.
#[derive(Clone, PartialEq, Eq)]
pub struct B64(pub Vec<u8>);

impl std::fmt::Debug for B64 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "B64(<{} bytes>)", self.0.len())
    }
}

impl B64 {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for B64 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for B64 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(s.as_bytes())
            .map(B64)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KdfParamsWire {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

/// `GET /v1/status` (new in 0.4.9): the server's status card, for any
/// signed-in account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResponse {
    pub server_version: String,
    /// Seconds since the server started.
    pub uptime_secs: u64,
    /// The database answered its integrity check.
    pub database_ok: bool,
    /// Failed sign-ins (a wrong password or two-factor code) in the last
    /// 24 hours: every account's for an admin, otherwise the account's own.
    pub failed_sign_ins: u32,
    /// `failed_sign_ins` counts every account (the caller is an admin).
    pub failed_sign_ins_all: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InfoResponse {
    pub server_version: String,
    pub api_version: u32,
    pub registration_open: bool,
    pub setup_needed: bool,
    pub require_2fa: bool,
    /// The server's sessions key (X25519, 32 bytes), which apps pin on first
    /// sign-in. Absent on a server without one (or one that predates server
    /// sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions_key: Option<B64>,
    /// Browser terminals are on: the web page may open SSH, Telnet and file
    /// sessions through the server's relay (the admin's `web_client`).
    /// When off, the page still signs in and shows and edits hosts. `None`
    /// from a server that predates the setting's new meaning: there the
    /// page was only served while it was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_terminals: Option<bool>,
    /// How many days "Remember me" keeps a browser signed in (the admin's
    /// [`AdminSettings::remember_days`]); 0 when an admin turned it off.
    /// `None` from a server that predates it: the sign-in page then offers
    /// no "Remember me".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_days: Option<u32>,
    /// Monitoring is on (the admin's [`AdminSettings::monitoring`]), so the
    /// host editor can say when Collect metrics does nothing. `None` from a
    /// server that predates the switch (monitoring was always on there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitoring: Option<bool>,
    /// Sign-in passkeys may unlock the vault on a device set up for it
    /// (#91; the admin's [`AdminSettings::device_unlock`]). `None` from a
    /// server that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_unlock: Option<bool>,
    /// Accounts may turn on unlocking with the account (the admin's
    /// [`AdminSettings::account_unlock`], and the server has a sessions
    /// key). `None` from a server that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_unlock: Option<bool>,
    /// Days the server keeps run history (#108; the admin's
    /// [`AdminSettings::history_days`]). `None` from a server that
    /// predates run history: apps then keep it on the device only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreloginRequest {
    /// The email address or the user name ([`LoginName`]).
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreloginResponse {
    pub salt: B64,
    pub kdf: KdfParamsWire,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub auth_key: B64,
    pub salt: B64,
    pub kdf: KdfParamsWire,
    pub vault_header: B64,
    pub setup_token: Option<String>,
    pub invite_token: Option<String>,
    pub device_name: String,
    /// For resetting the password with the recovery key later (older
    /// clients leave it out; they are enrolled at their next sign-in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<RecoveryEnrollRequest>,
}

/// What lets the server check a recovery key: the proof
/// `HKDF(account key, "opnterm recovery auth")` (stored as a hash) and the
/// account key sealed by the recovery key (the header's `by_recovery`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryEnrollRequest {
    pub recovery_auth: B64,
    pub sealed: B64,
}

/// `PUT /v1/account/recovery`: enrolls (or renews) the recovery check,
/// re-authenticated with the current auth key, so an access token alone
/// cannot plant one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountRecoveryRequest {
    pub current_auth_key: B64,
    pub recovery_auth: B64,
    pub sealed: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryStartRequest {
    pub email: String,
}

/// The account key sealed by the recovery key; for an address without an
/// account (or one not enrolled yet) a decoy that no key opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryStartResponse {
    pub sealed: B64,
    /// The account key sealed by a one-time code an admin made (admin
    /// recovery), or a decoy of the same length. Opened like `sealed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<B64>,
}

/// `GET /v1/account/admin-recovery`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AccountAdminRecovery {
    /// An admin turned admin recovery on.
    pub on: bool,
    /// The server's recovery public key (X25519), while on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<B64>,
    /// This account's key is sealed to it.
    pub enrolled: bool,
}

/// `PUT /v1/account/admin-recovery`: the account key sealed to the
/// server's recovery public key, after the person was told. The recovery
/// proof shows it is this account's key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminEscrowRequest {
    /// The public key it was sealed to (must still be the server's).
    pub public_key: B64,
    pub escrow: B64,
    pub recovery_auth: B64,
}

/// An admin's own X25519 identity: the public key, and the private key
/// sealed by the admin's account key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminIdentityKeys {
    pub public_key: B64,
    pub sealed: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminRecoveryEnable {
    pub current_auth_key: B64,
    pub public_key: B64,
    /// The private key sealed to this admin's identity.
    pub grant: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminRecoveryDisable {
    pub current_auth_key: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminRecoveryGrant {
    pub user_id: Uuid,
    pub grant: B64,
}

/// An admin who has an identity but not the recovery key yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminWithoutKey {
    pub user_id: Uuid,
    pub email: String,
    pub public_key: B64,
}

/// Someone asked the admins to restore their access.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryRequestRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub email: String,
    /// Unix seconds.
    pub created_at: i64,
    /// `pending`, `approved` (a code is out, until `expires_at`), `denied`,
    /// `used` or `expired`.
    pub state: String,
    /// The account's escrow, while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrow: Option<B64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// `GET /v1/admin/recovery`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AdminRecoveryStatus {
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<B64>,
    /// This admin's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<AdminIdentityKeys>,
    /// The private key sealed to this admin's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<B64>,
    #[serde(default)]
    pub without_key: Vec<AdminWithoutKey>,
    /// Accounts whose key is sealed to the public key, of `accounts`.
    pub enrolled: u32,
    pub accounts: u32,
    #[serde(default)]
    pub requests: Vec<RecoveryRequestRow>,
}

/// `POST /v1/admin/recovery/requests/{id}/approve`: the account key sealed
/// by the one-time code, and the account's recovery proof (which the server
/// compares with the account's).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminRecoveryApprove {
    pub handoff: B64,
    pub recovery_auth: B64,
}

/// A new master password set with the recovery key. All sessions end; the
/// person signs in again (with two-factor, if on).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryResetRequest {
    pub email: String,
    pub recovery_auth: B64,
    pub new_auth_key: B64,
    pub new_salt: B64,
    pub new_kdf: KdfParamsWire,
    pub new_vault_header: B64,
    /// The account key sealed by the new recovery key.
    pub new_sealed: B64,
    /// Needed when two-factor is on: a code from the app or a recovery code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginRequest {
    /// The email address or the user name ([`LoginName`]).
    pub email: String,
    pub auth_key: B64,
    pub device_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoginResponse {
    Ok(Tokens),
    TotpRequired {
        challenge: String,
    },
    TotpSetupRequired {
        challenge: String,
    },
    /// The temporary password of an account the installer made: the
    /// master password is chosen next ([`paths::LOGIN_ACCOUNT_SETUP`]).
    /// Servers before 0.4.4 never send it.
    AccountSetupRequired {
        challenge: String,
    },
}

/// The body of [`paths::LOGIN_ACCOUNT_SETUP`]: the vault made on the
/// device with the new master password, as at registration. Answered like
/// a sign-in (two-factor set-up next when the server requires it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountSetupRequest {
    pub challenge: String,
    pub auth_key: B64,
    pub salt: B64,
    pub kdf: KdfParamsWire,
    pub vault_header: B64,
    pub device_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<RecoveryEnrollRequest>,
}

/// What the browser needs to ask for a sign-in passkey
/// (`navigator.credentials.get`). No account is named: the passkey manager
/// offers the passkeys it has for this site.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyLoginOptions {
    /// Random, single use, good for a few minutes.
    pub challenge: B64,
    /// The site the passkeys belong to: the host of the server's address.
    pub rp_id: String,
    pub timeout_ms: u32,
}

/// The body of [`paths::LOGIN_PASSKEY`]: the passkey's assertion, as the
/// browser gave it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyLoginRequest {
    pub credential_id: B64,
    pub client_data_json: B64,
    pub authenticator_data: B64,
    pub signature: B64,
    pub device_name: String,
    /// This device's passkey unlock (#91), if it has one: when it was set
    /// up with this passkey, the [`Tokens`] carry the server's part of its
    /// key. Servers before 0.4.6 ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_unlock: Option<Uuid>,
}

/// A sign-in passkey's answer (`navigator.credentials.get`), as the
/// browser gave it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyAnswer {
    pub credential_id: B64,
    pub client_data_json: B64,
    pub authenticator_data: B64,
    pub signature: B64,
}

/// The body of `POST` [`paths::DEVICE_UNLOCKS`]: the master password's
/// auth key (setting up a way into the vault needs the password) and a
/// sign-in passkey's answer to a [`paths::DEVICE_UNLOCK_START`] challenge:
/// the passkey that will release the server's part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceUnlockEnrollRequest {
    pub current_auth_key: B64,
    pub answer: PasskeyAnswer,
}

/// The body of `POST /v1/account/device-unlocks/{id}/open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceUnlockOpenRequest {
    pub answer: PasskeyAnswer,
}

/// A device's passkey unlock: its id, and the server's part of its key
/// (32 random bytes). On its own it opens nothing: the device keeps the
/// other part.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceUnlockSecret {
    pub id: Uuid,
    pub secret: B64,
}

impl std::fmt::Debug for DeviceUnlockSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceUnlockSecret")
            .field("id", &self.id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// The body of `POST` [`paths::ACCOUNT_UNLOCK`]: the master password's
/// auth key (turning it on needs the password, once), and the vault keys
/// sealed by the client under `part`, a random 32-byte key it made. The
/// server keeps `sealed` as it is and `part` sealed under its sessions key.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUnlockEnrollRequest {
    pub current_auth_key: B64,
    pub part: B64,
    pub sealed: B64,
}

impl std::fmt::Debug for AccountUnlockEnrollRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountUnlockEnrollRequest")
            .field("current_auth_key", &"<redacted>")
            .field("part", &"<redacted>")
            .field("sealed", &"<redacted>")
            .finish()
    }
}

/// The body of `POST` [`paths::ACCOUNT_UNLOCK_OPEN`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUnlockOpenRequest {
    pub answer: PasskeyAnswer,
}

/// Unlock with the account: what opens the vault keys (`part`) and the
/// keys sealed under it (`sealed`), as [`AccountUnlockEnrollRequest`] gave
/// them.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUnlockSecret {
    pub part: B64,
    pub sealed: B64,
}

impl std::fmt::Debug for AccountUnlockSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountUnlockSecret(<redacted>)")
    }
}

/// `GET` [`paths::ACCOUNT_UNLOCK`]: whether it is on for this account, and
/// since when (seconds since 1970).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUnlockStatus {
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

/// What the browser needs to make a sign-in passkey
/// (`navigator.credentials.create`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyCreateOptions {
    pub challenge: B64,
    pub rp_id: String,
    /// The name the passkey manager shows for the site.
    pub rp_name: String,
    /// The account's id (its UUID's 16 bytes).
    pub user_id: B64,
    /// The account's user name, or its email.
    pub user_name: String,
    pub user_display_name: String,
    /// The account's passkeys, so the same one is not added twice.
    pub exclude: Vec<B64>,
    pub timeout_ms: u32,
}

/// The body of `POST` [`paths::ACCOUNT_PASSKEYS`]: the new passkey, and the
/// master password's auth key (adding a way in needs the password).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyAddRequest {
    pub current_auth_key: B64,
    /// What the person calls it ("Bitwarden", "Phone").
    pub name: String,
    pub client_data_json: B64,
    pub attestation_object: B64,
}

/// One sign-in passkey of the account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeyInfo {
    pub id: Uuid,
    pub name: String,
    /// Unix seconds.
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PasskeysResponse {
    pub passkeys: Vec<PasskeyInfo>,
}

/// The longest name a passkey can have, in characters.
pub const PASSKEY_NAME_MAX: usize = 64;

/// The body of [`paths::ACCOUNT_USERNAME`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsernameRequest {
    pub username: String,
}

/// The body of [`paths::TOKEN_REMEMBER`]. `{}` (a page that predates
/// "Remember me") is a cookie that ends when the browser closes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RememberRequest {
    /// "Remember me" was ticked: the cookie outlives the browser, for the
    /// admin's [`AdminSettings::remember_days`].
    #[serde(default)]
    pub remember: bool,
}

/// The answer of [`paths::TOKEN_RESUME`]. Nothing to resume is not an
/// error: every page load asks, and most have no cookie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResumeResponse {
    /// The cookie's session, with new tokens for the page.
    Resumed(Tokens),
    /// No cookie, or one the server no longer accepts.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpLoginRequest {
    pub challenge: String,
    /// 6 digits or a recovery code.
    pub code: String,
}

/// `Debug` redacts both tokens.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    /// Seconds.
    pub access_expires_in: u64,
    pub refresh_token: String,
    pub user: UserInfo,
    /// After a passkey sign-in that named this device's passkey unlock
    /// (#91): the server's part of its key. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_unlock_secret: Option<B64>,
    /// After a passkey sign-in to an account that turned on unlocking with
    /// the account: what opens its vault. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_unlock: Option<AccountUnlockSecret>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field("access_expires_in", &self.access_expires_in)
            .field("refresh_token", &"<redacted>")
            .field("user", &self.user)
            .field(
                "device_unlock_secret",
                &self.device_unlock_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("account_unlock", &self.account_unlock)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: Uuid,
    pub email: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
    /// Whether the server can check this account's recovery key; `None`
    /// from servers before 0.4.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_enrolled: Option<bool>,
    /// The account's user name, which signs in like the email. `None` from
    /// servers before 0.4.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultResponse {
    pub vault_header: B64,
    pub salt: B64,
    pub kdf: KdfParamsWire,
}

/// The server revokes all other sessions of the user on success.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_auth_key: B64,
    pub new_auth_key: B64,
    pub new_salt: B64,
    pub new_kdf: KdfParamsWire,
    pub new_vault_header: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpSetupRequest {
    /// The setup challenge from sign-in (when the server requires 2FA).
    #[serde(default)]
    pub challenge: Option<String>,
    /// Required with a bearer token: re-authentication, so an access token
    /// alone can't enroll a second factor.
    #[serde(default)]
    pub current_auth_key: Option<B64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpSetupResponse {
    pub secret_base32: String,
    pub otpauth_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpConfirmRequest {
    pub code: String,
    #[serde(default)]
    pub challenge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpConfirmResponse {
    pub recovery_codes: Vec<String>,
    /// Some when confirmed via a setup challenge.
    pub tokens: Option<Tokens>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpDisableRequest {
    pub current_auth_key: B64,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminSettings {
    pub registration_open: bool,
    pub require_2fa: bool,
    /// Browser terminals: the web page may reach hosts through the server's
    /// relay. (Before the server's web page it also decided whether the page
    /// was served at all.) A server that predates the web client leaves it
    /// out (`None`); in a `PUT`, `None` leaves it unchanged, so an older app
    /// cannot switch it off by saving the other settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_client: Option<bool>,
    /// Which server-session levels are on (both off by default). Like
    /// `web_client`: `None` from an older server, and `None` in a `PUT`
    /// leaves them unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_sessions: Option<server_sessions::Policy>,
    /// The animation the web page plays after signing in, unless a person
    /// chose their own ([`AccountPreferences`]); one of
    /// [`SIGNIN_ANIMATIONS`] ([`known_signin_animation`]). `None` from a
    /// server that predates it, and `None` in a `PUT` leaves it unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signin_animation: Option<String>,
    /// Look for a newer server release (the server asks GitHub once a day;
    /// off by default). `None` as for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_check: Option<bool>,
    /// New accounts may use server sessions (an admin can still turn it
    /// off for anyone). On for servers set up from 0.3.5 on, off before.
    /// `None` as for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_sessions_new_accounts: Option<bool>,
    /// Network discovery's switches. `None` as for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<discovery::Settings>,
    /// The longest "Remember me" keeps a browser signed in, in days
    /// (0 to [`REMEMBER_DAYS_MAX`]; 0 turns "Remember me" off). Lowering it
    /// shortens browsers already remembered too. `None` as for the fields
    /// above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_days: Option<u32>,
    /// Monitoring (#83): the server checks the hosts of its workspaces
    /// with Collect metrics on. Only works while server sessions are on. On unless an admin turned it off. `None` as for
    /// the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitoring: Option<bool>,
    /// Passkey unlock on a device (#91): a sign-in passkey releases the
    /// server's part of a key that, with the part the device keeps, opens
    /// the vault there without the master password. Each person still
    /// turns it on for a device. On unless an admin turned it off; turning
    /// it off removes every device's. `None` as for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_unlock: Option<bool>,
    /// Unlock with the account: each person may turn on that any passkey
    /// sign-in opens their vault, on any browser, without the master
    /// password. The server then keeps what opens it, sealed under its
    /// sessions key, so whoever has the server's database and that key can
    /// read those vaults. Off unless an admin turns it on (and only with a
    /// sessions key); turning it off removes every account's. `None` as
    /// for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_unlock: Option<bool>,
    /// Session limits and idle times (#116). `None` as for the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_limits: Option<server_sessions::Limits>,
    /// Days run history is kept (#108), [`history::DAYS_MIN`] to
    /// [`history::DAYS_MAX`]; [`history::DAYS_DEFAULT`] until an admin
    /// saves one. Lowering it drops older entries at once. `None` as for
    /// the fields above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_days: Option<u32>,
}

/// "Remember me" on a server where no admin set its period.
pub const REMEMBER_DAYS_DEFAULT: u32 = 30;
/// The longest period an admin can set for "Remember me".
pub const REMEMBER_DAYS_MAX: u32 = 365;

/// The sign-in animation when nobody chose one: the skin's own (Real Blood
/// on Cursed; every other skin goes straight in).
pub const DEFAULT_SIGNIN_ANIMATION: &str = "match_skin";

/// The sign-in animation values a server accepts and sends: the skin's own,
/// none, and Real Blood on any skin.
pub const SIGNIN_ANIMATIONS: [&str; 3] = [DEFAULT_SIGNIN_ANIMATION, "off", "real_blood"];

/// Whether `id` is a sign-in animation a server accepts (a removed one such
/// as `molten_pour` is not).
pub fn known_signin_animation(id: &str) -> bool {
    SIGNIN_ANIMATIONS.contains(&id)
}

/// A stored or received sign-in animation as it is read: a known value as it
/// is, anything else (a removed animation, a newer server's) as
/// [`DEFAULT_SIGNIN_ANIMATION`]. Never fails.
pub fn read_signin_animation(id: &str) -> &str {
    if known_signin_animation(id) {
        id
    } else {
        DEFAULT_SIGNIN_ANIMATION
    }
}

/// A sign-in animation id's shape: 1 to 32 of `a-z`, `0-9` and `_`, starting
/// with a letter. A server accepts only [`SIGNIN_ANIMATIONS`]
/// ([`known_signin_animation`]); the page reads any other as the default.
pub fn valid_animation_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A person's own settings for the web page (`GET`/`PUT`
/// [`paths::ACCOUNT_PREFERENCES`]).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AccountPreferences {
    /// Their sign-in animation, or `None` for the server's default.
    #[serde(default)]
    pub signin_animation: Option<String>,
    /// The server's default (in answers only; ignored in a `PUT`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_signin_animation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateInviteResponse {
    pub token: String,
    pub url: String,
    /// Unix seconds.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminUser {
    pub id: Uuid,
    pub email: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
    pub disabled: bool,
    pub created_at: i64,
    /// An admin allowed the account to use server sessions.
    #[serde(default)]
    pub server_sessions: bool,
    /// An admin allowed the account to use network discovery (admins
    /// always may).
    #[serde(default)]
    pub discovery: bool,
    /// How many sign-in passkeys the account has (`None` from a server
    /// before 0.4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passkeys: Option<u32>,
    /// Its server workspaces moved to keys the server holds too (`false`
    /// also from an older server).
    #[serde(default)]
    pub moved: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminUsersResponse {
    pub users: Vec<AdminUser>,
}

/// `GET /v1/admin/update`: this server's version and the newest release.
/// The server asks GitHub (at most once a day) only while the admin's
/// `update_check` is on; otherwise `latest` is `None`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub current: String,
    /// The admin's `update_check`.
    pub check: bool,
    /// The newest release's tag, as of `checked_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// Its release page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `latest` is newer than `current`.
    #[serde(default)]
    pub newer: bool,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    /// Why the last check failed, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The host has the updater the installer sets up (from 0.4.0), so an
    /// admin can update from here.
    #[serde(default)]
    pub can_update: bool,
    /// The last update the host's updater ran or is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateRun>,
    /// What "Go back" goes back to: the host's backup from before the last
    /// update (from 0.7.2). Absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback: Option<RollbackPoint>,
}

/// The state of the server from before an update.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RollbackPoint {
    pub version: String,
    /// When the backup was made (Unix seconds).
    pub at: i64,
}

/// An update by the host's updater.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateRun {
    /// `requested`, `running`, `done` or `failed`; going back: `going_back`,
    /// `rolled_back` or `failed`.
    pub state: String,
    pub version: String,
    /// Unix seconds.
    pub at: i64,
    /// Why it failed, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `POST /v1/admin/update/run`: the release to move to (newer than the
/// running server, as the last check found).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateRequest {
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisableUserRequest {
    pub disabled: bool,
}

/// When scheduled backups run. Hours and weekdays are UTC; weekday 0 is
/// Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "every", rename_all = "snake_case")]
pub enum BackupSchedule {
    Off,
    Daily { hour: u8 },
    Weekly { weekday: u8, hour: u8 },
}

/// An SFTP server to keep backups on. The server signs in with its own
/// key (`BackupStatus::sftp_public_key`) and only to a host whose key
/// matches `host_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpTarget {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// The folder on the SFTP server; must exist.
    pub directory: String,
    /// Pinned host key, as OpenSSH prints it (`SHA256:...`).
    pub host_key: String,
}

/// Where backups go. `Local` is the server's backup folder (on the host:
/// `OPNTERM_BACKUP_DIR` in `.env`, which may be a mounted SMB or NFS share).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackupTarget {
    Local,
    Sftp(SftpTarget),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSettings {
    pub schedule: BackupSchedule,
    /// How many backups to keep at the target (1-365); older ones made by
    /// this server are deleted after each backup.
    pub keep: u32,
    pub target: BackupTarget,
}

/// `PUT /v1/admin/backup`. Changing backup settings needs the admin's
/// current auth key, so a stolen access token can't send backups elsewhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetBackupRequest {
    pub settings: BackupSettings,
    pub current_auth_key: B64,
}

/// `POST /v1/admin/backup/key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewBackupKeyRequest {
    pub current_auth_key: B64,
}

/// The new backup key. Shown once: the server can't show it again, and a
/// backup can't be restored without it. `Debug` redacts it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct NewBackupKeyResponse {
    pub key: String,
    pub key_id: String,
}

impl std::fmt::Debug for NewBackupKeyResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewBackupKeyResponse")
            .field("key", &"<redacted>")
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// `POST /v1/admin/backup/probe`: the host to check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupProbeRequest {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupProbeResponse {
    /// As OpenSSH prints it: `SHA256:...`.
    pub host_key: String,
    /// E.g. `ssh-ed25519`.
    pub key_type: String,
}

/// One finished or failed backup run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupRun {
    pub started_at: i64,
    pub finished_at: i64,
    pub ok: bool,
    /// What happened, for the admin (never secrets).
    pub message: String,
    /// The file written, when `ok`.
    pub file: Option<String>,
    pub size: Option<u64>,
}

/// A backup file at the target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupFile {
    pub name: String,
    pub size: u64,
    /// From the file name (UTC unix seconds).
    pub created_at: i64,
}

/// `GET /v1/admin/backup`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupStatus {
    /// None until an admin saves settings.
    pub settings: Option<BackupSettings>,
    /// Identifies the current backup key (also written in each backup);
    /// None until one is created. Backups need a key.
    pub key_id: Option<String>,
    pub key_created_at: Option<i64>,
    /// The server's SSH public key (OpenSSH format), for the SFTP account's
    /// `authorized_keys`.
    pub sftp_public_key: String,
    /// The server's local backup folder exists and is writable.
    pub local_available: bool,
    pub running: bool,
    pub last_run: Option<BackupRun>,
    /// When the next scheduled backup is due (unix seconds).
    pub next_run_at: Option<i64>,
    /// The backups at the target as of the last run, newest first.
    pub backups: Vec<BackupFile>,
}

/// Serializes as `{}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    InvalidCredentials,
    TotpInvalid,
    Forbidden,
    NotFound,
    RegistrationClosed,
    InviteInvalid,
    SetupTokenInvalid,
    EmailTaken,
    RateLimited,
    AccountDisabled,
    UnsupportedApiVersion,
    TwoFactorRequired,
    Internal,
    /// The account is over its item or storage quota on the server.
    QuotaExceeded,
    /// An item or a request is larger than the server accepts.
    PayloadTooLarge,
    /// The relay does not connect to that address, port or protocol
    /// (the server's relay settings).
    RelayRefused,
    /// Too many relayed connections are open (for the account or the server).
    RelayBusy,
    /// Server sessions (at that level) are off on this server, or not allowed
    /// for this account.
    ServerSessionsOff,
    /// The bundle was sealed to a sessions key the server does not have
    /// (it changed): check the key again.
    SessionsKeyChanged,
    /// The account (or the server) has as many server sessions running as
    /// the server allows.
    ServerSessionsBusy,
    /// Another account has this user name.
    UsernameTaken,
    /// An approval rule holds this action (#110): ask for approval and
    /// send the approved request's id.
    ApprovalNeeded,
    /// The item's workspace moved to a key of its own: pull, then seal the
    /// item with that key.
    WorkspaceMoved,
    /// Another device handed over another key for this workspace first
    /// ([`ApiError::key_fp`] is the kept one).
    WorkspaceTaken,
    /// The server can't open this account's workspaces yet
    /// ([`hub::NOT_MOVED`]).
    NotMoved,
    /// The workspace is shared: its items go to its own store
    /// ([`sharing`]).
    WorkspaceShared,
    /// Any code this version does not know (sent by a newer server).
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::Unauthorized => 401,
            Self::InvalidCredentials => 401,
            Self::TotpInvalid => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::RegistrationClosed => 403,
            Self::InviteInvalid => 400,
            Self::SetupTokenInvalid => 400,
            Self::EmailTaken => 409,
            Self::RateLimited => 429,
            Self::AccountDisabled => 403,
            Self::UnsupportedApiVersion => 400,
            Self::TwoFactorRequired => 403,
            Self::Internal => 500,
            Self::QuotaExceeded => 413,
            Self::PayloadTooLarge => 413,
            Self::RelayRefused => 403,
            Self::RelayBusy => 429,
            Self::ServerSessionsOff => 403,
            Self::SessionsKeyChanged => 409,
            Self::ServerSessionsBusy => 429,
            Self::UsernameTaken => 409,
            Self::ApprovalNeeded => 403,
            Self::WorkspaceMoved => 409,
            Self::WorkspaceTaken => 409,
            Self::NotMoved => 403,
            Self::WorkspaceShared => 409,
            Self::Unknown => 500,
        }
    }
}

/// Size limits of encrypted item sync, shared by the server and the app.
pub mod sync_limits {
    /// Largest ciphertext of one item.
    pub const MAX_ITEM_BYTES: usize = 256 * 1024;
    /// Most items in one pull page or one push request.
    pub const PAGE_MAX_ITEMS: usize = 500;
    /// A pull page stops at this much raw ciphertext (always at least one
    /// item); the app splits its pushes the same way.
    pub const PAGE_MAX_BYTES: usize = 3 * 1024 * 1024;
    /// Largest push request body the server reads (base64 and JSON grow
    /// `PAGE_MAX_BYTES` by about 4/3).
    pub const PUSH_BODY_LIMIT: usize = 6 * 1024 * 1024;
    /// Pull page size when the query gives none.
    pub const DEFAULT_PULL_LIMIT: u32 = 500;
}

/// Which key sealed an item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seal {
    /// The account key, which only the account's devices have.
    #[default]
    Account,
    /// The key of its workspace, which the server holds too.
    Workspace,
}

/// One encrypted item as the server stores it: kind, names and payload are
/// all in `ciphertext`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncItem {
    pub id: Uuid,
    pub version: u64,
    /// Assigned by the server: the account's revision counter when this
    /// version was stored.
    pub revision: u64,
    pub ciphertext: B64,
    /// The workspace it was filed under; `None` for an item stored before
    /// the account's move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Uuid>,
    #[serde(default)]
    pub seal: Seal,
}

/// `GET /v1/sync/items?since=<revision>&limit=<n>`: items stored after
/// `since`. `limit` defaults to `DEFAULT_PULL_LIMIT`; the server caps it at
/// `PAGE_MAX_ITEMS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullQuery {
    pub since: u64,
    pub limit: u32,
}

impl Default for PullQuery {
    fn default() -> Self {
        Self {
            since: 0,
            limit: sync_limits::DEFAULT_PULL_LIMIT,
        }
    }
}

impl PullQuery {
    /// The query string, without the leading `?`.
    pub fn to_query(&self) -> String {
        format!("since={}&limit={}", self.since, self.limit)
    }

    /// Parse a query string (without `?`). Missing keys take their defaults,
    /// unknown keys are ignored; a value that is not a number is an error.
    pub fn parse(query: &str) -> Option<PullQuery> {
        let mut q = PullQuery::default();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "since" => q.since = v.parse().ok()?,
                "limit" => q.limit = v.parse().ok()?,
                _ => {}
            }
        }
        Some(q)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullResponse {
    /// Ordered by `revision`, ascending.
    pub items: Vec<SyncItem>,
    /// The account's revision counter when this page was read.
    pub server_revision: u64,
    /// More items follow: pull again with `since` = the last item's revision.
    pub has_more: bool,
    /// The last time this server was put back to older data (a rollback of
    /// an update, or a restored backup). Absent: never, or it predates this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_back: Option<RolledBack>,
}

/// One time a server was put back to older data. A device that has not
/// settled this one asks before it follows the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolledBack {
    /// Random, one per rollback.
    pub id: String,
    /// Unix seconds.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushItem {
    pub id: Uuid,
    /// The version this change was made on; 0 for a new item.
    pub base_version: u64,
    /// Must be greater than `base_version`.
    pub version: u64,
    /// The item is a deletion marker. Used by the server only to count the
    /// account's live items against its quota; the app trusts only what is
    /// inside the ciphertext.
    pub deleted: bool,
    pub ciphertext: B64,
    /// The workspace the app says it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Uuid>,
    #[serde(default)]
    pub seal: Seal,
}

/// `POST /v1/sync/items`: at most `PAGE_MAX_ITEMS` items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushRequest {
    pub items: Vec<PushItem>,
}

/// The outcome for one pushed item, in request order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PushResult {
    Accepted {
        id: Uuid,
        revision: u64,
    },
    /// The server holds a different version than `base_version`; nothing
    /// was written. `current` is what the server holds.
    Conflict {
        current: SyncItem,
    },
    /// Not stored (`payload_too_large`, `quota_exceeded`, `bad_request`, or
    /// `not_found` for a change based on an item the server does not hold).
    Rejected {
        id: Uuid,
        code: ErrorCode,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
    /// The account's revision counter after this push.
    pub server_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default)]
    pub retry_after: Option<u64>,
    /// With [`ErrorCode::WorkspaceTaken`]: the fingerprint of the key the
    /// server kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_fp: Option<String>,
}

/// The connection relay: lets a browser, which can't open TCP connections,
/// reach a host through the server. The browser asks for a ticket
/// ([`RelayTicketRequest`] to [`paths::RELAY_TICKET`]), then opens a
/// WebSocket to [`paths::RELAY`]`?ticket=<ticket>` within
/// [`relay::TICKET_TTL_SECS`]. Once the server has connected, it sends one
/// text message, [`RelayConnected`]; after that, binary messages carry the
/// connection's bytes both ways, unchanged. The server ends the WebSocket
/// with one of the [`relay`] close codes and a short reason in plain words.
///
/// For SSH the bytes are encrypted end to end: the server sees only where
/// the connection goes, when, and how many bytes. Telnet is not encrypted.
pub mod relay {
    /// How long a ticket can be used, from when it was issued.
    pub const TICKET_TTL_SECS: u64 = 30;
    /// The connection to the host failed (refused, timed out, unreachable).
    pub const CLOSE_CONNECT_FAILED: u16 = 4000;
    /// The ticket is unknown, used or expired, or the target is not allowed.
    pub const CLOSE_REFUSED: u16 = 4001;
    /// Too many relayed connections are open.
    pub const CLOSE_BUSY: u16 = 4002;
    /// Nothing was sent either way for too long.
    pub const CLOSE_IDLE: u16 = 4003;
    /// The session that asked for it ended (signed out, account disabled,
    /// or the web client was turned off).
    pub const CLOSE_SIGNED_OUT: u16 = 4004;
    /// The host closed the connection (or it broke).
    pub const CLOSE_HOST_CLOSED: u16 = 4005;
}

/// What a relayed connection carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayProtocol {
    Ssh,
    /// Not encrypted: the server can read it.
    Telnet,
    /// Sent by a newer client; refused.
    #[serde(other)]
    Unknown,
}

impl RelayProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Telnet => "telnet",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayTicketRequest {
    /// A host name or an IP address, as the user typed it.
    pub host: String,
    pub port: u16,
    pub protocol: RelayProtocol,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayTicketResponse {
    pub ticket: String,
    /// Seconds left to open the WebSocket.
    pub expires_in: u64,
}

impl std::fmt::Debug for RelayTicketResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayTicketResponse")
            .field("ticket", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// The relay's first message, once it has connected to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayConnected {
    /// The address it connected to (`ip:port`).
    pub address: String,
}

/// One relayed connection, as the admin sees it: metadata only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayLogEntry {
    pub email: String,
    /// The browser's address.
    pub client_ip: String,
    /// What was asked for (a name or an address).
    pub host: String,
    /// The address connected to; empty if none was.
    pub address: String,
    pub port: u16,
    pub protocol: RelayProtocol,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds; `None` while it is open.
    pub ended_at: Option<i64>,
    /// Bytes from the browser to the host.
    pub bytes_up: u64,
    /// Bytes from the host to the browser.
    pub bytes_down: u64,
    /// How it ended, in plain words ("open" while it is).
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelayLogResponse {
    /// Newest first.
    pub entries: Vec<RelayLogEntry>,
}

/// The longest user name.
pub const USERNAME_MAX: usize = 32;

/// Trim, lowercase and validate a user name: 1 to [`USERNAME_MAX`] of
/// `a-z`, `0-9`, `.`, `_` and `-`, starting with a letter or a digit.
pub fn normalize_username(s: &str) -> Option<String> {
    let u = s.trim().to_lowercase();
    let ok = !u.is_empty()
        && u.len() <= USERNAME_MAX
        && u.starts_with(|c: char| c.is_ascii_alphanumeric())
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    ok.then_some(u)
}

/// A user name made from an email address's part before the `@`: what is
/// not allowed becomes `-`, cut to [`USERNAME_MAX`]; `user` if nothing is
/// left. The server adds a number when it is taken.
pub fn username_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or_default().to_lowercase();
    let mapped: String = local
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = mapped.trim_start_matches(['.', '_', '-']);
    let cut: String = trimmed.chars().take(USERNAME_MAX).collect();
    normalize_username(&cut).unwrap_or_else(|| "user".into())
}

/// What a person signs in with: an email address (it has an `@`) or a
/// user name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginName {
    Email(String),
    Username(String),
}

impl LoginName {
    /// Normalized, or `None` when it is neither a valid email nor a valid
    /// user name.
    pub fn parse(s: &str) -> Option<LoginName> {
        if s.contains('@') {
            normalize_email(s).map(LoginName::Email)
        } else {
            normalize_username(s).map(LoginName::Username)
        }
    }

    /// As sent to the server (normalized).
    pub fn as_str(&self) -> &str {
        match self {
            LoginName::Email(s) | LoginName::Username(s) => s,
        }
    }
}

/// Trim, lowercase and validate an email address; `None` if it is not acceptable.
pub fn normalize_email(s: &str) -> Option<String> {
    let e = s.trim().to_lowercase();
    if e.is_empty() || e.len() > 254 || e.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = e.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return None;
    }
    Some(e)
}
