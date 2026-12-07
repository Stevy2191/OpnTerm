// SPDX-License-Identifier: GPL-3.0-or-later
//! One method per server API endpoint.

use opnterm_proto::{
    AccountSetupRequest, AdminSettings, AdminUsersResponse, ApiError, BackupProbeRequest,
    BackupProbeResponse, BackupStatus, ChangePasswordRequest, CreateInviteResponse,
    DisableUserRequest, Empty, InfoResponse, LoginRequest, LoginResponse, LogoutRequest,
    NewBackupKeyRequest, NewBackupKeyResponse, PreloginRequest, PreloginResponse, PullResponse,
    PushRequest, PushResponse, RefreshRequest, RegisterRequest, RelayLogResponse,
    RelayTicketRequest, RelayTicketResponse, SetBackupRequest, Tokens, TotpConfirmRequest,
    TotpConfirmResponse, TotpDisableRequest, TotpLoginRequest, TotpSetupRequest, TotpSetupResponse,
    UsernameRequest, VaultResponse, paths, server_sessions as ss,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::SyncError;
use crate::transport::{Method, Transport};

/// The server API over a [`Transport`]. Holds no credentials: every
/// authenticated call takes the access token.
pub struct ServerClient<T> {
    transport: T,
    /// The weakest password hashing the flows accept from a server or a
    /// header: the client default (see `KdfParams::meets_client_minimum`).
    kdf_floor: opnterm_vault::KdfParams,
    /// The parameters for a new password (a password change): the client
    /// default.
    new_kdf: opnterm_vault::KdfParams,
}

fn to_value<B: Serialize>(b: &B) -> Result<Value, SyncError> {
    serde_json::to_value(b).map_err(|e| SyncError::Protocol(e.to_string()))
}

/// Turns a non-success answer into an error. Gateway errors without an API
/// error body (a proxy in front of a stopped server) count as network
/// errors.
fn error_of(status: u16, body: Value) -> SyncError {
    match serde_json::from_value::<ApiError>(body) {
        Ok(e) => SyncError::Api(e),
        Err(_) if matches!(status, 502..=504) => {
            SyncError::Network(format!("the server is not answering (HTTP {status})"))
        }
        Err(_) => SyncError::Protocol(format!("unexpected answer (HTTP {status})")),
    }
}

impl<T: Transport> ServerClient<T> {
    pub fn new(transport: T) -> Self {
        ServerClient {
            transport,
            kdf_floor: opnterm_vault::KdfParams::default(),
            new_kdf: opnterm_vault::KdfParams::default(),
        }
    }

    /// Tests only (feature `test-util`): accept cheaper KDF parameters,
    /// and use them for a new password.
    #[cfg(feature = "test-util")]
    pub fn with_kdf_floor(mut self, floor: opnterm_vault::KdfParams) -> Self {
        self.kdf_floor = floor;
        self.new_kdf = floor;
        self
    }

    /// The KDF parameters a new password gets.
    pub(crate) fn new_kdf(&self) -> opnterm_vault::KdfParams {
        self.new_kdf
    }

    /// `Err(WeakKdf)` unless `kdf` is at least the client's floor.
    pub(crate) fn check_kdf(&self, kdf: &opnterm_vault::KdfParams) -> Result<(), SyncError> {
        if kdf.at_least(&self.kdf_floor) {
            Ok(())
        } else {
            Err(SyncError::WeakKdf)
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Any authenticated call (the level 2 calls in [`crate::level2`]).
    pub(crate) async fn authed<R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        access: &str,
    ) -> Result<R, SyncError> {
        self.call(method, path, body, Some(access)).await
    }

    async fn call<R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> Result<R, SyncError> {
        let (status, value) = self.transport.send(method, path, body, bearer).await?;
        if !(200..300).contains(&status) {
            return Err(error_of(status, value));
        }
        serde_json::from_value(value).map_err(|e| SyncError::Protocol(format!("{path}: {e}")))
    }

    pub async fn info(&self) -> Result<InfoResponse, SyncError> {
        self.call(Method::Get, paths::INFO, None, None).await
    }

    pub async fn prelogin(&self, email: &str) -> Result<PreloginResponse, SyncError> {
        let body = to_value(&PreloginRequest {
            email: email.to_string(),
        })?;
        self.call(Method::Post, paths::PRELOGIN, Some(body), None)
            .await
    }

    pub async fn register(&self, req: &RegisterRequest) -> Result<LoginResponse, SyncError> {
        self.call(Method::Post, paths::REGISTER, Some(to_value(req)?), None)
            .await
    }

    pub async fn login(&self, req: &LoginRequest) -> Result<LoginResponse, SyncError> {
        self.call(Method::Post, paths::LOGIN, Some(to_value(req)?), None)
            .await
    }

    /// The first sign-in of an account the installer made: the new vault.
    pub async fn account_setup(
        &self,
        req: &AccountSetupRequest,
    ) -> Result<LoginResponse, SyncError> {
        self.call(
            Method::Post,
            paths::LOGIN_ACCOUNT_SETUP,
            Some(to_value(req)?),
            None,
        )
        .await
    }

    /// A new user name for the signed-in account.
    pub async fn set_username(&self, access: &str, username: &str) -> Result<(), SyncError> {
        let body = to_value(&UsernameRequest {
            username: username.to_string(),
        })?;
        let _: Empty = self
            .call(
                Method::Put,
                paths::ACCOUNT_USERNAME,
                Some(body),
                Some(access),
            )
            .await?;
        Ok(())
    }

    /// A sign-in passkey's challenge (#70).
    pub async fn passkey_login_start(
        &self,
    ) -> Result<opnterm_proto::PasskeyLoginOptions, SyncError> {
        self.call(
            Method::Post,
            paths::LOGIN_PASSKEY_START,
            Some(to_value(&Empty {})?),
            None,
        )
        .await
    }

    /// Signs in with the passkey's answer.
    pub async fn passkey_login(
        &self,
        req: &opnterm_proto::PasskeyLoginRequest,
    ) -> Result<LoginResponse, SyncError> {
        self.call(
            Method::Post,
            paths::LOGIN_PASSKEY,
            Some(to_value(req)?),
            None,
        )
        .await
    }

    /// The account's sign-in passkeys.
    pub async fn passkeys(
        &self,
        access: &str,
    ) -> Result<opnterm_proto::PasskeysResponse, SyncError> {
        self.call(Method::Get, paths::ACCOUNT_PASSKEYS, None, Some(access))
            .await
    }

    /// What the browser needs to make a new sign-in passkey.
    pub async fn passkey_add_start(
        &self,
        access: &str,
    ) -> Result<opnterm_proto::PasskeyCreateOptions, SyncError> {
        self.call(
            Method::Post,
            paths::ACCOUNT_PASSKEYS_START,
            Some(to_value(&Empty {})?),
            Some(access),
        )
        .await
    }

    pub async fn passkey_add(
        &self,
        access: &str,
        req: &opnterm_proto::PasskeyAddRequest,
    ) -> Result<opnterm_proto::PasskeysResponse, SyncError> {
        self.call(
            Method::Post,
            paths::ACCOUNT_PASSKEYS,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn passkey_remove(
        &self,
        access: &str,
        id: uuid::Uuid,
    ) -> Result<opnterm_proto::PasskeysResponse, SyncError> {
        let path = format!("{}/{id}", paths::ACCOUNT_PASSKEYS);
        self.call(Method::Delete, &path, None, Some(access)).await
    }

    /// A challenge for a sign-in passkey's answer that sets up or uses
    /// this device's passkey unlock (#91).
    pub async fn device_unlock_start(
        &self,
        access: &str,
    ) -> Result<opnterm_proto::PasskeyLoginOptions, SyncError> {
        self.call(
            Method::Post,
            paths::DEVICE_UNLOCK_START,
            Some(to_value(&Empty {})?),
            Some(access),
        )
        .await
    }

    pub async fn device_unlock_enroll(
        &self,
        access: &str,
        req: &opnterm_proto::DeviceUnlockEnrollRequest,
    ) -> Result<opnterm_proto::DeviceUnlockSecret, SyncError> {
        self.call(
            Method::Post,
            paths::DEVICE_UNLOCKS,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn device_unlock_open(
        &self,
        access: &str,
        id: uuid::Uuid,
        req: &opnterm_proto::DeviceUnlockOpenRequest,
    ) -> Result<opnterm_proto::DeviceUnlockSecret, SyncError> {
        let path = format!("{}/{id}/open", paths::DEVICE_UNLOCKS);
        self.call(Method::Post, &path, Some(to_value(req)?), Some(access))
            .await
    }

    pub async fn account_unlock_status(
        &self,
        access: &str,
    ) -> Result<opnterm_proto::AccountUnlockStatus, SyncError> {
        self.call(Method::Get, paths::ACCOUNT_UNLOCK, None, Some(access))
            .await
    }

    pub async fn account_unlock_enroll(
        &self,
        access: &str,
        req: &opnterm_proto::AccountUnlockEnrollRequest,
    ) -> Result<opnterm_proto::AccountUnlockStatus, SyncError> {
        self.call(
            Method::Post,
            paths::ACCOUNT_UNLOCK,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn account_unlock_open(
        &self,
        access: &str,
        req: &opnterm_proto::AccountUnlockOpenRequest,
    ) -> Result<opnterm_proto::AccountUnlockSecret, SyncError> {
        self.call(
            Method::Post,
            paths::ACCOUNT_UNLOCK_OPEN,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn account_unlock_remove(&self, access: &str) -> Result<(), SyncError> {
        let _: Empty = self
            .call(Method::Delete, paths::ACCOUNT_UNLOCK, None, Some(access))
            .await?;
        Ok(())
    }

    pub async fn device_unlock_remove(
        &self,
        access: &str,
        id: uuid::Uuid,
    ) -> Result<(), SyncError> {
        let path = format!("{}/{id}", paths::DEVICE_UNLOCKS);
        let _: Empty = self.call(Method::Delete, &path, None, Some(access)).await?;
        Ok(())
    }

    pub async fn login_totp(&self, req: &TotpLoginRequest) -> Result<LoginResponse, SyncError> {
        self.call(Method::Post, paths::LOGIN_TOTP, Some(to_value(req)?), None)
            .await
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<Tokens, SyncError> {
        let body = to_value(&RefreshRequest {
            refresh_token: refresh_token.to_string(),
        })?;
        self.call(Method::Post, paths::TOKEN_REFRESH, Some(body), None)
            .await
    }

    /// In a browser: asks the server to set the cookie that resumes this
    /// session after a reload ([`Self::resume`]). `remember`: "Remember me"
    /// was ticked, so the cookie outlives the browser.
    pub async fn remember(&self, access: &str, remember: bool) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Post,
                paths::TOKEN_REMEMBER,
                Some(to_value(&opnterm_proto::RememberRequest { remember })?),
                Some(access),
            )
            .await?;
        Ok(())
    }

    /// In a browser: tokens for the session of the cookie
    /// [`Self::remember`] set, which the browser sends by itself.
    pub async fn resume(&self) -> Result<opnterm_proto::ResumeResponse, SyncError> {
        self.call(
            Method::Post,
            paths::TOKEN_RESUME,
            Some(to_value(&Empty {})?),
            None,
        )
        .await
    }

    pub async fn logout(&self, refresh_token: &str) -> Result<(), SyncError> {
        let body = to_value(&LogoutRequest {
            refresh_token: refresh_token.to_string(),
        })?;
        let _: Empty = self
            .call(Method::Post, paths::LOGOUT, Some(body), None)
            .await?;
        Ok(())
    }

    /// Items stored after revision `since`, at most `limit` (one page).
    pub async fn sync_pull(
        &self,
        access: &str,
        since: u64,
        limit: u32,
    ) -> Result<PullResponse, SyncError> {
        let path = format!("{}?since={since}&limit={limit}", paths::SYNC_ITEMS);
        self.call(Method::Get, &path, None, Some(access)).await
    }

    /// Stores changed items (one request: at most 500 items).
    pub async fn sync_push(
        &self,
        access: &str,
        req: &PushRequest,
    ) -> Result<PushResponse, SyncError> {
        self.call(
            Method::Post,
            paths::SYNC_ITEMS,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn vault(&self, access: &str) -> Result<VaultResponse, SyncError> {
        self.call(Method::Get, paths::ACCOUNT_VAULT, None, Some(access))
            .await
    }

    pub async fn change_password(
        &self,
        access: &str,
        req: &ChangePasswordRequest,
    ) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Post,
                paths::ACCOUNT_PASSWORD,
                Some(to_value(req)?),
                Some(access),
            )
            .await?;
        Ok(())
    }

    /// Enrolls the recovery check of the signed-in account.
    pub async fn admin_recovery_get<R: serde::de::DeserializeOwned>(
        &self,
        access: &str,
        path: &str,
    ) -> Result<R, SyncError> {
        self.call(Method::Get, path, None, Some(access)).await
    }

    /// `PUT`/`POST` an admin recovery request whose answer is empty.
    pub async fn admin_recovery_send<B: serde::Serialize>(
        &self,
        access: Option<&str>,
        put: bool,
        path: &str,
        body: &B,
    ) -> Result<(), SyncError> {
        let m = if put { Method::Put } else { Method::Post };
        let _: Empty = self.call(m, path, Some(to_value(body)?), access).await?;
        Ok(())
    }

    pub async fn enroll_recovery(
        &self,
        access: &str,
        req: &opnterm_proto::AccountRecoveryRequest,
    ) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Put,
                paths::ACCOUNT_RECOVERY,
                Some(to_value(req)?),
                Some(access),
            )
            .await?;
        Ok(())
    }

    /// Before sign-in: the account key sealed by the recovery key (or a
    /// decoy).
    pub async fn recovery_start(
        &self,
        email: &str,
    ) -> Result<opnterm_proto::RecoveryStartResponse, SyncError> {
        let body = to_value(&opnterm_proto::RecoveryStartRequest {
            email: email.to_string(),
        })?;
        self.call(Method::Post, paths::RECOVERY_START, Some(body), None)
            .await
    }

    /// Before sign-in: a new master password, with the recovery proof.
    pub async fn recovery_reset(
        &self,
        req: &opnterm_proto::RecoveryResetRequest,
    ) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Post,
                paths::RECOVERY_RESET,
                Some(to_value(req)?),
                None,
            )
            .await?;
        Ok(())
    }

    /// With a sign-in challenge (`req.challenge`) and no bearer, or with a
    /// bearer and `req.current_auth_key`.
    pub async fn totp_setup(
        &self,
        bearer: Option<&str>,
        req: &TotpSetupRequest,
    ) -> Result<TotpSetupResponse, SyncError> {
        self.call(
            Method::Post,
            paths::TOTP_SETUP,
            Some(to_value(req)?),
            bearer,
        )
        .await
    }

    pub async fn totp_confirm(
        &self,
        bearer: Option<&str>,
        req: &TotpConfirmRequest,
    ) -> Result<TotpConfirmResponse, SyncError> {
        self.call(
            Method::Post,
            paths::TOTP_CONFIRM,
            Some(to_value(req)?),
            bearer,
        )
        .await
    }

    pub async fn totp_disable(
        &self,
        access: &str,
        req: &TotpDisableRequest,
    ) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Post,
                paths::TOTP_DISABLE,
                Some(to_value(req)?),
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn account_preferences(
        &self,
        access: &str,
    ) -> Result<opnterm_proto::AccountPreferences, SyncError> {
        self.call(Method::Get, paths::ACCOUNT_PREFERENCES, None, Some(access))
            .await
    }

    pub async fn set_account_preferences(
        &self,
        access: &str,
        p: &opnterm_proto::AccountPreferences,
    ) -> Result<opnterm_proto::AccountPreferences, SyncError> {
        self.call(
            Method::Put,
            paths::ACCOUNT_PREFERENCES,
            Some(to_value(p)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_settings(&self, access: &str) -> Result<AdminSettings, SyncError> {
        self.call(Method::Get, paths::ADMIN_SETTINGS, None, Some(access))
            .await
    }

    pub async fn admin_set_settings(
        &self,
        access: &str,
        s: &AdminSettings,
    ) -> Result<AdminSettings, SyncError> {
        self.call(
            Method::Put,
            paths::ADMIN_SETTINGS,
            Some(to_value(s)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_create_invite(
        &self,
        access: &str,
    ) -> Result<CreateInviteResponse, SyncError> {
        self.call(
            Method::Post,
            paths::ADMIN_INVITES,
            Some(to_value(&Empty {})?),
            Some(access),
        )
        .await
    }

    pub async fn relay_ticket(
        &self,
        access: &str,
        req: &RelayTicketRequest,
    ) -> Result<RelayTicketResponse, SyncError> {
        self.call(
            Method::Post,
            paths::RELAY_TICKET,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_relay_log(&self, access: &str) -> Result<RelayLogResponse, SyncError> {
        self.call(Method::Get, paths::ADMIN_RELAY_LOG, None, Some(access))
            .await
    }

    pub async fn server_sessions(&self, access: &str) -> Result<ss::Status, SyncError> {
        self.call(Method::Get, paths::SERVER_SESSIONS, None, Some(access))
            .await
    }

    pub async fn hand_off(
        &self,
        access: &str,
        bundle: &ss::SealedBundle,
    ) -> Result<ss::HandoffResponse, SyncError> {
        let body = to_value(bundle)?;
        self.call(
            Method::Post,
            paths::SERVER_SESSIONS_HANDOFF,
            Some(body),
            Some(access),
        )
        .await
    }

    pub async fn withdraw_handoff(&self, access: &str, id: uuid::Uuid) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Delete,
                &paths::server_sessions_handoff(id),
                None,
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn start_server_session(
        &self,
        access: &str,
        req: &ss::StartRequest,
    ) -> Result<ss::StartResponse, SyncError> {
        self.call(
            Method::Post,
            paths::SERVER_SESSIONS_START,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn running_server_sessions(
        &self,
        access: &str,
    ) -> Result<ss::RunningList, SyncError> {
        self.call(
            Method::Get,
            paths::SERVER_SESSIONS_RUNNING,
            None,
            Some(access),
        )
        .await
    }

    pub async fn end_server_session(&self, access: &str, id: uuid::Uuid) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Delete,
                &paths::server_session(id),
                None,
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn server_session_ticket(
        &self,
        access: &str,
        id: uuid::Uuid,
        req: &ss::TicketRequest,
    ) -> Result<ss::TicketResponse, SyncError> {
        self.call(
            Method::Post,
            &paths::server_session_ticket(id),
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn server_session_exec(
        &self,
        access: &str,
        id: uuid::Uuid,
        req: &ss::ExecRequest,
    ) -> Result<ss::ExecResponse, SyncError> {
        self.call(
            Method::Post,
            &paths::server_session_exec(id),
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_set_server_sessions(
        &self,
        access: &str,
        user: uuid::Uuid,
        allowed: bool,
    ) -> Result<(), SyncError> {
        let body = to_value(&ss::AllowRequest { allowed })?;
        let _: Empty = self
            .call(
                Method::Put,
                &paths::admin_user_server_sessions(user),
                Some(body),
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn admin_server_sessions_log(
        &self,
        access: &str,
    ) -> Result<ss::LogResponse, SyncError> {
        self.call(
            Method::Get,
            paths::ADMIN_SERVER_SESSIONS_LOG,
            None,
            Some(access),
        )
        .await
    }

    pub async fn admin_users(&self, access: &str) -> Result<AdminUsersResponse, SyncError> {
        self.call(Method::Get, paths::ADMIN_USERS, None, Some(access))
            .await
    }

    pub async fn admin_set_disabled(
        &self,
        access: &str,
        user: uuid::Uuid,
        disabled: bool,
    ) -> Result<(), SyncError> {
        let body = to_value(&DisableUserRequest { disabled })?;
        let _: Empty = self
            .call(
                Method::Post,
                &paths::admin_user_disable(user),
                Some(body),
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn admin_reset_two_factor(
        &self,
        access: &str,
        user: uuid::Uuid,
    ) -> Result<(), SyncError> {
        let _: Empty = self
            .call(
                Method::Post,
                &paths::admin_user_reset_two_factor(user),
                Some(serde_json::json!({})),
                Some(access),
            )
            .await?;
        Ok(())
    }

    /// With `refresh` ("Check now"), the server asks GitHub again.
    pub async fn admin_update_status(
        &self,
        access: &str,
        refresh: bool,
    ) -> Result<opnterm_proto::UpdateStatus, SyncError> {
        let path = if refresh {
            format!("{}?refresh=1", paths::ADMIN_UPDATE)
        } else {
            paths::ADMIN_UPDATE.to_string()
        };
        self.call(Method::Get, &path, None, Some(access)).await
    }

    pub async fn admin_update_run(&self, access: &str, version: &str) -> Result<(), SyncError> {
        let body = to_value(&opnterm_proto::UpdateRequest {
            version: version.to_string(),
        })?;
        let _: Empty = self
            .call(
                Method::Post,
                paths::ADMIN_UPDATE_RUN,
                Some(body),
                Some(access),
            )
            .await?;
        Ok(())
    }

    pub async fn admin_backup_status(&self, access: &str) -> Result<BackupStatus, SyncError> {
        self.call(Method::Get, paths::ADMIN_BACKUP, None, Some(access))
            .await
    }

    pub async fn admin_set_backup(
        &self,
        access: &str,
        req: &SetBackupRequest,
    ) -> Result<BackupStatus, SyncError> {
        self.call(
            Method::Put,
            paths::ADMIN_BACKUP,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_new_backup_key(
        &self,
        access: &str,
        req: &NewBackupKeyRequest,
    ) -> Result<NewBackupKeyResponse, SyncError> {
        self.call(
            Method::Post,
            paths::ADMIN_BACKUP_KEY,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }

    pub async fn admin_backup_run(&self, access: &str) -> Result<BackupStatus, SyncError> {
        self.call(
            Method::Post,
            paths::ADMIN_BACKUP_RUN,
            Some(to_value(&Empty {})?),
            Some(access),
        )
        .await
    }

    pub async fn admin_backup_probe(
        &self,
        access: &str,
        req: &BackupProbeRequest,
    ) -> Result<BackupProbeResponse, SyncError> {
        self.call(
            Method::Post,
            paths::ADMIN_BACKUP_PROBE,
            Some(to_value(req)?),
            Some(access),
        )
        .await
    }
}
