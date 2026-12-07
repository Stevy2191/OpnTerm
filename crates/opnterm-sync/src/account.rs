// SPDX-License-Identifier: GPL-3.0-or-later
//! What a signed-in device does with its account (Settings → Workspaces):
//! change the master password, turn two-factor on or off, sign out, and the
//! admin calls. Every call gets its access token from [`fresh_access`].
//!
//! What leaves the device here: the auth keys (current and new, HKDF of the
//! master key), the new salt, KDF parameters and sealed vault header, the
//! two-factor codes, the server's own tokens, and admin settings. The
//! password, master key, vault key, account key and recovery key never do.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use opnterm_core::secret::Secret;
use opnterm_proto::{
    AdminSettings, AdminUsersResponse, B64, BackupProbeRequest, BackupProbeResponse,
    BackupSettings, BackupStatus, ChangePasswordRequest, CreateInviteResponse, ErrorCode,
    KdfParamsWire, NewBackupKeyRequest, NewBackupKeyResponse, SetBackupRequest, TotpDisableRequest,
    TotpSetupRequest, TotpSetupResponse, UserInfo,
};
use opnterm_vault::{AuthKey, UnlockedVault, VaultError, VaultHeader};
use zeroize::Zeroizing;

use crate::client::ServerClient;
use crate::flows::{RefreshOutcome, Session, refresh_if_needed};
use crate::transport::Transport;
use crate::{SyncError, blocking, unix_now};

struct Inner {
    session: Mutex<Session>,
    /// Bumped on every refresh: the new refresh token must be stored.
    rotation: AtomicU64,
    signed_out: AtomicBool,
    /// Held while refreshing or signing out, so the single-use refresh
    /// token is never sent twice.
    refresh: tokio::sync::Mutex<()>,
    /// Calls started with [`SharedSession::begin`] and not finished.
    in_flight: AtomicUsize,
}

/// A call with the session is running (from [`SharedSession::begin`] until
/// dropped). The app does not lock while one is: the call may rotate the
/// refresh token, and the new one must be stored before the vault locks.
pub struct Busy(Arc<Inner>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One device's session with a server, shared by everything that calls the
/// server for that workspace. Refreshes are serialized: concurrent callers
/// wait for the one refresh in flight and then use its access token.
///
/// The app stores the refresh token again whenever [`Self::rotation`]
/// grew, and signs the workspace out when [`Self::is_signed_out`].
#[derive(Clone)]
pub struct SharedSession(Arc<Inner>);

impl std::fmt::Debug for SharedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedSession")
            .field("user", &self.user())
            .field("rotation", &self.rotation())
            .field("signed_out", &self.is_signed_out())
            .finish_non_exhaustive()
    }
}

impl SharedSession {
    pub fn new(session: Session) -> Self {
        SharedSession(Arc::new(Inner {
            session: Mutex::new(session),
            rotation: AtomicU64::new(0),
            signed_out: AtomicBool::new(false),
            refresh: tokio::sync::Mutex::new(()),
            in_flight: AtomicUsize::new(0),
        }))
    }

    /// Marks a call as running until the returned guard is dropped. Take it
    /// before handing the call to the runtime, and drop it with the result.
    pub fn begin(&self) -> Busy {
        self.0.in_flight.fetch_add(1, Ordering::SeqCst);
        Busy(self.0.clone())
    }

    /// Whether a call (or a refresh) is running.
    pub fn is_busy(&self) -> bool {
        self.0.in_flight.load(Ordering::SeqCst) > 0 || self.0.refresh.try_lock().is_err()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Session> {
        self.0.session.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The account as the server last described it (admin, two-factor).
    pub fn user(&self) -> UserInfo {
        self.lock().user.clone()
    }

    /// The current session (a copy).
    pub fn session(&self) -> Session {
        self.lock().clone()
    }

    /// The refresh token to store.
    pub fn refresh_token(&self) -> Secret {
        self.lock().refresh_token.clone()
    }

    /// How many times the refresh token was rotated.
    pub fn rotation(&self) -> u64 {
        self.0.rotation.load(Ordering::SeqCst)
    }

    /// The server ended the session (or this device signed out).
    pub fn is_signed_out(&self) -> bool {
        self.0.signed_out.load(Ordering::SeqCst)
    }

    /// Waits for a refresh in flight, so its (older) account info cannot
    /// overwrite this change.
    async fn set_totp_enabled(&self, on: bool) {
        let _guard = self.0.refresh.lock().await;
        self.lock().user.totp_enabled = on;
    }

    async fn set_username(&self, name: String) {
        let _guard = self.0.refresh.lock().await;
        self.lock().user.username = Some(name);
    }

    async fn set_recovery_enrolled(&self) {
        let _guard = self.0.refresh.lock().await;
        self.lock().user.recovery_enrolled = Some(true);
    }

    /// Notes a sign-out answer.
    pub(crate) fn note<R>(&self, r: Result<R, SyncError>) -> Result<R, SyncError> {
        if let Err(e) = &r
            && e.is_signed_out()
        {
            self.0.signed_out.store(true, Ordering::SeqCst);
        }
        r
    }
}

/// A usable access token: refreshed (once, whoever asks) when it has less
/// than a minute left. A refused refresh marks the session signed out.
pub async fn fresh_access<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Secret, SyncError> {
    if shared.is_signed_out() {
        return Err(SyncError::SignedOut);
    }
    let _guard = shared.0.refresh.lock().await;
    if shared.is_signed_out() {
        return Err(SyncError::SignedOut);
    }
    let mut s = shared.session();
    match shared.note(refresh_if_needed(client, &mut s, unix_now()).await)? {
        RefreshOutcome::Fresh => Ok(s.access_token),
        RefreshOutcome::Refreshed => {
            let access = s.access_token.clone();
            *shared.lock() = s;
            shared.0.rotation.fetch_add(1, Ordering::SeqCst);
            Ok(access)
        }
        RefreshOutcome::SignedOut => {
            shared.0.signed_out.store(true, Ordering::SeqCst);
            Err(SyncError::SignedOut)
        }
    }
}

pub(crate) fn b64(k: &AuthKey) -> B64 {
    B64(k.as_bytes().to_vec())
}

fn wrong_password(e: VaultError) -> SyncError {
    match e {
        VaultError::WrongPassword | VaultError::Tampered => SyncError::WrongPassword,
        e => SyncError::Vault(e),
    }
}

/// The server refused the current auth key: the password is wrong (or the
/// header cached here is out of date).
pub(crate) fn refused_key(e: SyncError) -> SyncError {
    match e.code() {
        Some(ErrorCode::InvalidCredentials) => SyncError::WrongPassword,
        _ => e,
    }
}

/// Checks `password` against the cached header on this device (one Argon2
/// run) and returns the vault and the current auth key. A wrong password
/// sends nothing.
pub(crate) async fn verify_password<T: Transport>(
    client: &ServerClient<T>,
    header: &VaultHeader,
    password: &str,
) -> Result<(UnlockedVault, AuthKey), SyncError> {
    if !header.is_server() {
        return Err(SyncError::Vault(VaultError::Malformed));
    }
    client.check_kdf(&header.kdf)?;
    let pw = Zeroizing::new(password.to_string());
    let h = header.clone();
    blocking(move || h.unlock_server(&pw))
        .await?
        .map_err(wrong_password)
}

/// Changes the master password of a server account: checks the current
/// password against the cached header (one Argon2 run), seals the account
/// key under the new one with a new salt and the client's current KDF
/// parameters (one Argon2 run), and sends the new auth key and header in
/// one request authenticated with the current auth key. Returns the new
/// header to cache. The server ends the account's other sessions.
pub async fn change_password<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    current: &str,
    new_password: &str,
) -> Result<VaultHeader, SyncError> {
    let (vault, current_key) = verify_password(client, header, current).await?;
    let kdf = client.new_kdf();
    client.check_kdf(&kdf)?;
    let pw = Zeroizing::new(new_password.to_string());
    let h = header.clone();
    let (new_header, new_key) =
        blocking(move || vault.change_server_password_with(&h, &pw, kdf)).await??;
    let header_bytes =
        serde_json::to_vec(&new_header).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let req = ChangePasswordRequest {
        current_auth_key: b64(&current_key),
        new_auth_key: b64(&new_key),
        new_salt: B64(new_header.salt.to_vec()),
        new_kdf: KdfParamsWire {
            m_kib: new_header.kdf.m_kib,
            t: new_header.kdf.t,
            p: new_header.kdf.p,
        },
        new_vault_header: B64(header_bytes),
    };
    let access = fresh_access(client, shared).await?;
    match shared.note(client.change_password(access.expose(), &req).await) {
        Ok(()) => Ok(new_header),
        // The server checked the key we derived from a password that opens
        // the cached header: if the account's header is not that one, the
        // password was changed on another computer.
        Err(e) if e.code() == Some(ErrorCode::InvalidCredentials) => {
            match server_header(client, shared).await {
                Ok(h) if h != *header && h != new_header => {
                    Err(SyncError::PasswordChangedElsewhere)
                }
                _ => Err(SyncError::WrongPassword),
            }
        }
        // A definite refusal: nothing changed.
        Err(e) if definite(&e) => Err(e),
        // No clear answer (the connection dropped, a gateway error): the
        // change may have been applied. The server's header says.
        Err(e) => match server_header(client, shared).await {
            Ok(h) if h == new_header => Ok(new_header),
            _ => Err(e),
        },
    }
}

/// Lets the server check this account's recovery key later, for accounts
/// made before 0.4.0, when the vault was just unlocked with the master
/// password (`auth` comes from the same Argon2 run, `proof` is
/// `vault.recovery_auth()`). Does nothing when the
/// server already says it can; best effort otherwise (an older server, or
/// no connection: tried again at the next unlock).
pub async fn enroll_recovery_key<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    proof: &opnterm_vault::RecoveryAuth,
    header: &VaultHeader,
    auth: &AuthKey,
) {
    if shared.user().recovery_enrolled == Some(true) || !header.is_server() {
        return;
    }
    let req = opnterm_proto::AccountRecoveryRequest {
        current_auth_key: b64(auth),
        recovery_auth: B64(proof.as_bytes().to_vec()),
        sealed: B64(header.by_recovery.clone()),
    };
    let Ok(access) = fresh_access(client, shared).await else {
        return;
    };
    if shared
        .note(client.enroll_recovery(access.expose(), &req).await)
        .is_ok()
    {
        shared.set_recovery_enrolled().await;
    }
}

/// The server refused the request for a reason it named (a 4xx answer):
/// it did not apply it.
pub(crate) fn definite(e: &SyncError) -> bool {
    match e {
        SyncError::Api(a) => {
            !matches!(a.code, ErrorCode::Internal | ErrorCode::Unknown)
                && (400..500).contains(&a.code.http_status())
        }
        SyncError::SignedOut => true,
        _ => false,
    }
}

/// The account's vault header as the server holds it now.
async fn server_header<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<VaultHeader, SyncError> {
    let access = fresh_access(client, shared).await?;
    let v = shared.note(client.vault(access.expose()).await)?;
    serde_json::from_slice(v.vault_header.as_bytes())
        .map_err(|_| SyncError::Protocol("the vault header is not readable".into()))
}

/// Starts two-factor setup from Settings: the password is checked on this
/// device first, then the server gets the access token and the current
/// auth key. Returns the secret and `otpauth://` URL for the QR code.
pub async fn start_two_factor<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
) -> Result<TotpSetupResponse, SyncError> {
    let (_vault, key) = verify_password(client, header, password).await?;
    let req = TotpSetupRequest {
        challenge: None,
        current_auth_key: Some(b64(&key)),
    };
    let access = fresh_access(client, shared).await?;
    shared
        .note(client.totp_setup(Some(access.expose()), &req).await)
        .map_err(refused_key)
}

/// Confirms two-factor setup with a code from the authenticator app;
/// returns the 10 one-time recovery codes (show them once).
pub async fn confirm_two_factor<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    code: &str,
) -> Result<Vec<String>, SyncError> {
    let req = opnterm_proto::TotpConfirmRequest {
        code: code.trim().to_string(),
        challenge: None,
    };
    let access = fresh_access(client, shared).await?;
    let res = shared.note(client.totp_confirm(Some(access.expose()), &req).await)?;
    shared.set_totp_enabled(true).await;
    Ok(res.recovery_codes)
}

/// Turns two-factor off: the password (checked here first) and a code from
/// the authenticator app or a recovery code. Refused with
/// [`SyncError::TwoFactorLocked`] while the server requires two-factor.
pub async fn disable_two_factor<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
    code: &str,
) -> Result<(), SyncError> {
    let (_vault, key) = verify_password(client, header, password).await?;
    let req = TotpDisableRequest {
        current_auth_key: b64(&key),
        code: code.trim().to_string(),
    };
    let access = fresh_access(client, shared).await?;
    match shared.note(client.totp_disable(access.expose(), &req).await) {
        Ok(()) => {
            shared.set_totp_enabled(false).await;
            Ok(())
        }
        Err(e) if e.code() == Some(ErrorCode::TwoFactorRequired) => Err(SyncError::TwoFactorLocked),
        // Turned off meanwhile (another computer): it is off. The server's
        // exact text is pinned by apps/opnterm-server/tests/api.rs
        // (`totp_disable_when_off_message`); keep the two in step.
        Err(SyncError::Api(a))
            if a.code == ErrorCode::BadRequest && a.message.contains("two-factor is not on") =>
        {
            shared.set_totp_enabled(false).await;
            Err(SyncError::TwoFactorAlreadyOff)
        }
        Err(e) => Err(refused_key(e)),
    }
}

/// Signs this device out: the server revokes its session. Waits for a
/// refresh in flight, so the token sent is the current one. The session
/// counts as signed out afterwards even if the server could not be told.
pub async fn sign_out<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<(), SyncError> {
    let _guard = shared.0.refresh.lock().await;
    let token = shared.refresh_token();
    shared.0.signed_out.store(true, Ordering::SeqCst);
    match client.logout(token.expose()).await {
        Err(e) if !e.is_signed_out() => Err(e),
        _ => Ok(()),
    }
}

/// One page of the account's items stored after revision `since`.
pub async fn pull_items<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    since: u64,
) -> Result<opnterm_proto::PullResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .sync_pull(
                access.expose(),
                since,
                opnterm_proto::sync_limits::DEFAULT_PULL_LIMIT,
            )
            .await,
    )
}

/// Stores changed items of the account.
pub async fn push_items<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &opnterm_proto::PushRequest,
) -> Result<opnterm_proto::PushResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.sync_push(access.expose(), req).await)
}

/// The person's own web page settings, with the server's defaults.
/// In a browser: has the server set the cookie that resumes this session
/// after a reload ([`crate::resume_from_cookie`]); with `remember` ("Remember
/// me"), one that outlives the browser.
pub async fn remember<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    remember: bool,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.remember(access.expose(), remember).await)
}

pub async fn account_preferences<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::AccountPreferences, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.account_preferences(access.expose()).await)
}

/// A new user name for the account (it signs in like the email). Returns
/// it as the server keeps it (lowercase); a malformed one is refused here.
pub async fn set_username<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    name: &str,
) -> Result<String, SyncError> {
    let name = opnterm_proto::normalize_username(name).ok_or(SyncError::BadUsername)?;
    let access = fresh_access(client, shared).await?;
    shared.note(client.set_username(access.expose(), &name).await)?;
    shared.set_username(name.clone()).await;
    Ok(name)
}

pub async fn set_account_preferences<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    p: &opnterm_proto::AccountPreferences,
) -> Result<opnterm_proto::AccountPreferences, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.set_account_preferences(access.expose(), p).await)
}

/// Registration and two-factor settings (admins only).
pub async fn admin_settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<AdminSettings, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_settings(access.expose()).await)
}

pub async fn admin_set_settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    settings: &AdminSettings,
) -> Result<AdminSettings, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_set_settings(access.expose(), settings).await)
}

/// A single-use invite link, valid for 7 days.
pub async fn admin_create_invite<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<CreateInviteResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_create_invite(access.expose()).await)
}

/// A one-time ticket for a relayed connection (the web client's SSH and
/// Telnet; see `opnterm_proto::relay`).
pub async fn relay_ticket<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &opnterm_proto::RelayTicketRequest,
) -> Result<opnterm_proto::RelayTicketResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.relay_ticket(access.expose(), req).await)
}

/// The newest relayed connections (admins only).
pub async fn admin_relay_log<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::RelayLogResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_relay_log(access.expose()).await)
}

pub async fn admin_users<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<AdminUsersResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_users(access.expose()).await)
}

/// What this account may do with server sessions, and the server's
/// sessions key (check it against the pinned one, see [`crate::pin`]).
pub async fn server_sessions<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::server_sessions::Status, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.server_sessions(access.expose()).await)
}

/// Hands the server a bundle sealed to its sessions key (seal it with
/// [`crate::pin::seal_for`], which checks the pin first).
pub async fn hand_off<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    bundle: &opnterm_proto::server_sessions::SealedBundle,
) -> Result<opnterm_proto::server_sessions::HandoffResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.hand_off(access.expose(), bundle).await)
}

/// Starts a session on the server from a handoff.
pub async fn start_server_session<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    req: &opnterm_proto::server_sessions::StartRequest,
) -> Result<opnterm_proto::server_sessions::StartResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.start_server_session(access.expose(), req).await)
}

/// This account's sessions running on the server.
pub async fn running_server_sessions<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::server_sessions::RunningList, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.running_server_sessions(access.expose()).await)
}

/// Ends a session running on the server.
pub async fn end_server_session<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.end_server_session(access.expose(), id).await)
}

/// A one-time ticket to attach to a running session.
pub async fn server_session_ticket<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
    req: &opnterm_proto::server_sessions::TicketRequest,
) -> Result<opnterm_proto::server_sessions::TicketResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.server_session_ticket(access.expose(), id, req).await)
}

/// Runs `command` on running session `id`'s SSH connection (no terminal)
/// and returns its output and exit status.
pub async fn server_session_exec<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
    command: &str,
) -> Result<opnterm_proto::server_sessions::ExecResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    let req = opnterm_proto::server_sessions::ExecRequest {
        command: command.to_string(),
    };
    shared.note(client.server_session_exec(access.expose(), id, &req).await)
}

/// Withdraws a handoff no session has used yet.
pub async fn withdraw_handoff<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.withdraw_handoff(access.expose(), id).await)
}

/// Lets an account use server sessions, or takes that away (admins).
pub async fn admin_set_server_sessions<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    user: uuid::Uuid,
    allowed: bool,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .admin_set_server_sessions(access.expose(), user, allowed)
            .await,
    )
}

/// The newest server-session events (admins).
pub async fn admin_server_sessions_log<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::server_sessions::LogResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_server_sessions_log(access.expose()).await)
}

/// Disables or enables another account (the server refuses your own).
pub async fn admin_set_disabled<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    user: uuid::Uuid,
    disabled: bool,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .admin_set_disabled(access.expose(), user, disabled)
            .await,
    )
}

/// Turns another account's two-factor off and signs it out everywhere (for
/// someone who lost their authenticator and recovery codes).
pub async fn admin_reset_two_factor<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    user: uuid::Uuid,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_reset_two_factor(access.expose(), user).await)
}

/// The server's version and, when the admin turned the check on, the
/// newest release.
pub async fn admin_update_status<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    refresh: bool,
) -> Result<opnterm_proto::UpdateStatus, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_update_status(access.expose(), refresh).await)
}

/// Asks the host's updater to move the server to `version` (admins only).
pub async fn admin_update_run<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    version: &str,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_update_run(access.expose(), version).await)
}

/// Server backups: status, last run and the backups kept (admins only).
pub async fn admin_backup_status<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<BackupStatus, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_backup_status(access.expose()).await)
}

/// Saves backup settings. The password is checked on this device first;
/// the server gets the current auth key, so a stolen access token can't
/// redirect backups.
pub async fn admin_set_backup<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
    settings: BackupSettings,
) -> Result<BackupStatus, SyncError> {
    let (_vault, key) = verify_password(client, header, password).await?;
    let req = SetBackupRequest {
        settings,
        current_auth_key: b64(&key),
    };
    let access = fresh_access(client, shared).await?;
    shared
        .note(client.admin_set_backup(access.expose(), &req).await)
        .map_err(refused_key)
}

/// A new backup key (password checked here first). Show it once: the
/// server can't show it again, and backups can't be restored without it.
pub async fn admin_new_backup_key<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
) -> Result<NewBackupKeyResponse, SyncError> {
    let (_vault, key) = verify_password(client, header, password).await?;
    let req = NewBackupKeyRequest {
        current_auth_key: b64(&key),
    };
    let access = fresh_access(client, shared).await?;
    shared
        .note(client.admin_new_backup_key(access.expose(), &req).await)
        .map_err(refused_key)
}

/// Starts a backup on the server now; poll [`admin_backup_status`] until
/// `running` is false.
pub async fn admin_backup_run<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<BackupStatus, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_backup_run(access.expose()).await)
}

/// The host key of an SFTP server, as the OpnTerm server sees it, for the
/// admin to compare and pin.
pub async fn admin_backup_probe<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: &str,
    port: u16,
) -> Result<BackupProbeResponse, SyncError> {
    let req = BackupProbeRequest {
        host: host.trim().to_string(),
        port,
    };
    let access = fresh_access(client, shared).await?;
    shared.note(client.admin_backup_probe(access.expose(), &req).await)
}
