// SPDX-License-Identifier: GPL-3.0-or-later
//! Account flows over [`ServerClient`]: check a server, create an account,
//! sign in (with two-factor), refresh and sign out.
//!
//! Each flow runs Argon2 at most once, on tokio's blocking pool. What
//! leaves the device: the email, the auth key (HKDF of the master key, from
//! which neither the password nor the vault key can be computed), the salt
//! and KDF parameters, the sealed vault header, the device name, setup or
//! invite tokens, two-factor codes, and the server's own tokens.

use opnterm_core::secret::Secret;
use opnterm_proto::{
    API_VERSION, AccountSetupRequest, B64, InfoResponse, KdfParamsWire, LoginName, LoginRequest,
    LoginResponse, RegisterRequest, Tokens, TotpConfirmRequest, TotpLoginRequest, TotpSetupRequest,
    TotpSetupResponse, UserInfo, VaultResponse, normalize_email,
};
use opnterm_vault::{
    AuthKey, KdfParams, RecoveryKey, ServerKeys, UnlockedVault, VaultHeader, auth_key_for,
    create_server_vault, derive_server_keys,
};
use zeroize::Zeroizing;

use crate::address::JoinToken;
use crate::client::ServerClient;
use crate::transport::Transport;
use crate::{SyncError, blocking, unix_now};

/// Refresh the access token when it has less than this left (seconds).
const REFRESH_MARGIN: u64 = 60;

/// A signed-in device. `Debug` redacts the tokens.
#[derive(Clone)]
pub struct Session {
    pub user: UserInfo,
    pub access_token: Secret,
    /// Unix seconds.
    pub access_expires_at: u64,
    pub refresh_token: Secret,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("user", &self.user)
            .field("access_expires_at", &self.access_expires_at)
            .finish_non_exhaustive()
    }
}

impl Session {
    pub fn from_tokens(t: Tokens, now: u64) -> Session {
        Session {
            user: t.user,
            access_token: Secret::from(t.access_token),
            access_expires_at: now.saturating_add(t.access_expires_in),
            refresh_token: Secret::from(t.refresh_token),
        }
    }

    fn needs_refresh(&self, now: u64) -> bool {
        self.access_expires_at.saturating_sub(now) < REFRESH_MARGIN
    }
}

/// A signed-in account with its vault unlocked on this device.
pub struct SignedIn {
    pub vault: UnlockedVault,
    pub header: VaultHeader,
    pub session: Session,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

/// How the vault gets unlocked once the sign-in finishes.
enum Unlock {
    /// Keys from the sign-in's Argon2 run, for the header the server holds.
    Keys {
        keys: ServerKeys,
        salt: [u8; 16],
        kdf: KdfParams,
        /// Only for the fallback when the fetched header was sealed with
        /// other parameters than prelogin returned. None when signing in
        /// with stored keys (a passkey in the web client).
        password: Option<Zeroizing<String>>,
    },
    /// A new account: the vault was made on this device.
    Ready {
        vault: UnlockedVault,
        header: VaultHeader,
    },
}

/// A sign-in waiting for its second factor. Holds the keys from the one
/// Argon2 run; `Debug` shows nothing secret.
pub struct PendingSignIn {
    challenge: Secret,
    unlock: Box<Unlock>,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingSignIn(<redacted>)")
    }
}

// Made once per sign-in and moved a few times: the size of `SignedIn`
// does not matter here.
#[allow(clippy::large_enum_variant)]
pub enum SignInOutcome {
    SignedIn(SignedIn),
    /// Enter a code from the authenticator app (or a recovery code):
    /// [`complete_totp`].
    TotpRequired(PendingSignIn),
    /// The server requires two-factor and the account has none yet:
    /// [`start_totp_setup`], then [`confirm_totp_setup`].
    TotpSetupRequired(PendingSignIn),
    /// The temporary password of an account the installer made: choose
    /// the master password with [`complete_account_setup`].
    AccountSetupRequired(PendingAccountSetup),
}

/// A first sign-in with a temporary password, waiting for the master
/// password. `Debug` shows nothing secret.
pub struct PendingAccountSetup {
    challenge: Secret,
}

impl std::fmt::Debug for PendingAccountSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingAccountSetup(<redacted>)")
    }
}

impl std::fmt::Debug for SignInOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedIn(s) => write!(f, "SignedIn({s:?})"),
            Self::TotpRequired(_) => f.write_str("TotpRequired"),
            Self::TotpSetupRequired(_) => f.write_str("TotpSetupRequired"),
            Self::AccountSetupRequired(_) => f.write_str("AccountSetupRequired"),
        }
    }
}

/// A new account. Show `recovery` to the user once.
#[derive(Debug)]
pub struct CreateOutcome {
    pub recovery: RecoveryKey,
    pub next: SignInOutcome,
}

pub enum RefreshOutcome {
    /// The access token is still good.
    Fresh,
    /// New tokens: store the new refresh token (the old one is used up).
    Refreshed,
    /// The server ended this device's session (signed out elsewhere,
    /// refresh token reused, account disabled). Sign in again.
    SignedOut,
}

fn wire(k: &KdfParams) -> KdfParamsWire {
    KdfParamsWire {
        m_kib: k.m_kib,
        t: k.t,
        p: k.p,
    }
}

fn from_wire(k: &KdfParamsWire) -> KdfParams {
    KdfParams {
        m_kib: k.m_kib,
        t: k.t,
        p: k.p,
    }
}

fn salt16(b: &B64) -> Result<[u8; 16], SyncError> {
    b.as_bytes()
        .try_into()
        .map_err(|_| SyncError::Protocol("salt is not 16 bytes".into()))
}

fn auth_b64(k: &AuthKey) -> B64 {
    B64(k.as_bytes().to_vec())
}

/// `GET /v1/info`; refuses a server whose API version this app does not
/// speak.
pub async fn check_server<T: Transport>(
    client: &ServerClient<T>,
) -> Result<InfoResponse, SyncError> {
    let info = client.info().await?;
    if info.api_version != API_VERSION {
        return Err(SyncError::UnsupportedServer {
            server_api: info.api_version,
        });
    }
    Ok(info)
}

/// Creates an account with the default KDF parameters.
pub async fn create_account<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
    password: &str,
    device_name: &str,
    token: Option<JoinToken>,
) -> Result<CreateOutcome, SyncError> {
    create_account_with(
        client,
        email,
        password,
        device_name,
        token,
        KdfParams::default(),
    )
    .await
}

/// Creates the vault on this device (one Argon2 run) and registers the
/// account with the auth key and the sealed header.
pub async fn create_account_with<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
    password: &str,
    device_name: &str,
    token: Option<JoinToken>,
    kdf: KdfParams,
) -> Result<CreateOutcome, SyncError> {
    let email = normalize_email(email).ok_or(SyncError::BadEmail)?;
    client.check_kdf(&kdf)?;
    let pw = Zeroizing::new(password.to_string());
    let (vault, header, recovery, auth) = blocking(move || create_server_vault(&pw, kdf)).await??;
    let header_bytes =
        serde_json::to_vec(&header).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let (setup_token, invite_token) = match token {
        Some(JoinToken::Setup(t)) => (Some(t), None),
        Some(JoinToken::Invite(t)) => (None, Some(t)),
        None => (None, None),
    };
    let req = RegisterRequest {
        email,
        auth_key: auth_b64(&auth),
        salt: B64(header.salt.to_vec()),
        kdf: wire(&header.kdf),
        vault_header: B64(header_bytes),
        setup_token,
        invite_token,
        device_name: device_name.to_string(),
        recovery: Some(opnterm_proto::RecoveryEnrollRequest {
            recovery_auth: B64(vault.recovery_auth().as_bytes().to_vec()),
            sealed: B64(header.by_recovery.clone()),
        }),
    };
    let res = client.register(&req).await?;
    let next = new_vault_outcome(res, vault, header)?;
    Ok(CreateOutcome { recovery, next })
}

/// After a new vault was registered (an account made, or set up after its
/// temporary password): signed in, or two-factor set-up first.
fn new_vault_outcome(
    res: LoginResponse,
    vault: UnlockedVault,
    header: VaultHeader,
) -> Result<SignInOutcome, SyncError> {
    Ok(match res {
        LoginResponse::Ok(tokens) => SignInOutcome::SignedIn(SignedIn {
            vault,
            header,
            session: Session::from_tokens(tokens, unix_now()),
        }),
        LoginResponse::TotpSetupRequired { challenge } => {
            SignInOutcome::TotpSetupRequired(PendingSignIn {
                challenge: Secret::from(challenge),
                unlock: Box::new(Unlock::Ready { vault, header }),
            })
        }
        LoginResponse::TotpRequired { .. } | LoginResponse::AccountSetupRequired { .. } => {
            return Err(SyncError::Protocol(
                "a new vault cannot need a code or a set-up".into(),
            ));
        }
    })
}

/// The first sign-in of an account the installer made: makes the vault
/// with the chosen master password (default KDF) and hands it to the
/// server, which drops the temporary password. Show `recovery` once.
pub async fn complete_account_setup<T: Transport>(
    client: &ServerClient<T>,
    pending: PendingAccountSetup,
    password: &str,
    device_name: &str,
) -> Result<CreateOutcome, SyncError> {
    complete_account_setup_with(client, pending, password, device_name, KdfParams::default()).await
}

/// [`complete_account_setup`] with given KDF parameters (tests).
pub async fn complete_account_setup_with<T: Transport>(
    client: &ServerClient<T>,
    pending: PendingAccountSetup,
    password: &str,
    device_name: &str,
    kdf: KdfParams,
) -> Result<CreateOutcome, SyncError> {
    client.check_kdf(&kdf)?;
    let pw = Zeroizing::new(password.to_string());
    let (vault, header, recovery, auth) = blocking(move || create_server_vault(&pw, kdf)).await??;
    let header_bytes =
        serde_json::to_vec(&header).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let req = AccountSetupRequest {
        challenge: pending.challenge.expose().to_string(),
        auth_key: auth_b64(&auth),
        salt: B64(header.salt.to_vec()),
        kdf: wire(&header.kdf),
        vault_header: B64(header_bytes),
        device_name: device_name.to_string(),
        recovery: Some(opnterm_proto::RecoveryEnrollRequest {
            recovery_auth: B64(vault.recovery_auth().as_bytes().to_vec()),
            sealed: B64(header.by_recovery.clone()),
        }),
    };
    let res = client.account_setup(&req).await?;
    let next = new_vault_outcome(res, vault, header)?;
    Ok(CreateOutcome { recovery, next })
}

/// Signs in with the email (or the user name) and master password:
/// prelogin, one Argon2 run for both keys, login with the auth key, then
/// (once signed in) fetches the vault header and unlocks it with the vault
/// key from the same run.
pub async fn sign_in<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
    password: &str,
    device_name: &str,
) -> Result<SignInOutcome, SyncError> {
    let email = LoginName::parse(email)
        .ok_or(SyncError::BadLoginName)?
        .as_str()
        .to_string();
    let pre = client.prelogin(&email).await?;
    let salt = salt16(&pre.salt)?;
    let kdf = from_wire(&pre.kdf);
    // Before any derivation: a server must not get an auth key made with
    // weaker hashing than the client's own default.
    client.check_kdf(&kdf)?;
    let pw = Zeroizing::new(password.to_string());
    let pw2 = pw.clone();
    let keys = blocking(move || derive_server_keys(&pw2, &salt, &kdf)).await??;
    let req = LoginRequest {
        email,
        auth_key: auth_b64(&keys.auth),
        device_name: device_name.to_string(),
    };
    let res = client.login(&req).await?;
    let unlock = Unlock::Keys {
        keys,
        salt,
        kdf,
        password: Some(pw),
    };
    login_outcome(client, res, unlock).await
}

/// Signs in with keys derived earlier from the master password (kept by
/// the web client under a passkey), with no Argon2 run. `salt` and `kdf`
/// are the ones the keys were derived with: if the server's differ, the
/// password was changed since and the keys are no good
/// (`PasswordChangedElsewhere`); nothing is sent then.
pub async fn sign_in_with_keys<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
    keys: ServerKeys,
    salt: [u8; 16],
    kdf: KdfParams,
    device_name: &str,
) -> Result<SignInOutcome, SyncError> {
    let email = LoginName::parse(email)
        .ok_or(SyncError::BadLoginName)?
        .as_str()
        .to_string();
    let pre = client.prelogin(&email).await?;
    if salt16(&pre.salt)? != salt || from_wire(&pre.kdf) != kdf {
        return Err(SyncError::PasswordChangedElsewhere);
    }
    client.check_kdf(&kdf)?;
    let req = LoginRequest {
        email,
        auth_key: auth_b64(&keys.auth),
        device_name: device_name.to_string(),
    };
    let res = client.login(&req).await?;
    let unlock = Unlock::Keys {
        keys,
        salt,
        kdf,
        password: None,
    };
    login_outcome(client, res, unlock).await
}

async fn login_outcome<T: Transport>(
    client: &ServerClient<T>,
    res: LoginResponse,
    unlock: Unlock,
) -> Result<SignInOutcome, SyncError> {
    match res {
        LoginResponse::Ok(tokens) => {
            let session = Session::from_tokens(tokens, unix_now());
            Ok(SignInOutcome::SignedIn(
                finish_or_sign_out(client, unlock, session).await?,
            ))
        }
        LoginResponse::TotpRequired { challenge } => {
            Ok(SignInOutcome::TotpRequired(PendingSignIn {
                challenge: Secret::from(challenge),
                unlock: Box::new(unlock),
            }))
        }
        LoginResponse::TotpSetupRequired { challenge } => {
            Ok(SignInOutcome::TotpSetupRequired(PendingSignIn {
                challenge: Secret::from(challenge),
                unlock: Box::new(unlock),
            }))
        }
        // The keys came from the temporary password: no vault to unlock.
        LoginResponse::AccountSetupRequired { challenge } => {
            Ok(SignInOutcome::AccountSetupRequired(PendingAccountSetup {
                challenge: Secret::from(challenge),
            }))
        }
    }
}

pub(crate) fn parse_header(v: &VaultResponse) -> Result<VaultHeader, SyncError> {
    let header: VaultHeader = serde_json::from_slice(v.vault_header.as_bytes())
        .map_err(|_| SyncError::Protocol("the vault header is not readable".into()))?;
    if !header.is_server() {
        return Err(SyncError::Protocol(
            "the account's vault header is not a server vault".into(),
        ));
    }
    Ok(header)
}

/// Fetches the header (if not made here) and unlocks the vault.
async fn finish<T: Transport>(
    client: &ServerClient<T>,
    unlock: Unlock,
    session: Session,
) -> Result<SignedIn, SyncError> {
    match unlock {
        Unlock::Ready { vault, header } => Ok(SignedIn {
            vault,
            header,
            session,
        }),
        Unlock::Keys {
            keys,
            salt,
            kdf,
            password,
        } => {
            let v = client.vault(session.access_token.expose()).await?;
            let header = parse_header(&v)?;
            client.check_kdf(&header.kdf)?;
            let vault = if header.salt == salt && header.kdf == kdf {
                header.unlock_with_server_keys(&keys)?
            } else if let Some(password) = password {
                // The server returned other parameters at prelogin than the
                // header was sealed with (it should not): a full unlock.
                let h = header.clone();
                blocking(move || h.unlock(&password)).await??
            } else {
                return Err(SyncError::PasswordChangedElsewhere);
            };
            let mut session = session;
            if session.user.recovery_enrolled == Some(false) {
                enroll_recovery(client, &mut session, &vault, &header, &keys.auth).await;
            }
            Ok(SignedIn {
                vault,
                header,
                session,
            })
        }
    }
}

/// Lets the server check this account's recovery key later (accounts made
/// before 0.4.0). Best effort: a failure leaves it for the next sign-in.
async fn enroll_recovery<T: Transport>(
    client: &ServerClient<T>,
    session: &mut Session,
    vault: &UnlockedVault,
    header: &VaultHeader,
    auth: &AuthKey,
) {
    let req = opnterm_proto::AccountRecoveryRequest {
        current_auth_key: auth_b64(auth),
        recovery_auth: B64(vault.recovery_auth().as_bytes().to_vec()),
        sealed: B64(header.by_recovery.clone()),
    };
    // Refused or not reached: tried again at the next sign-in.
    if client
        .enroll_recovery(session.access_token.expose(), &req)
        .await
        .is_ok()
    {
        session.user.recovery_enrolled = Some(true);
    }
}

/// A refused code can be retried; a challenge the server no longer knows
/// (expired, used up) cannot: no pending sign-in, start over.
fn retry_or_start_over(e: SyncError, pending: PendingSignIn) -> (SyncError, Option<PendingSignIn>) {
    if e.is_signed_out() {
        (e, None)
    } else {
        (e, Some(pending))
    }
}

/// [`finish`]; if the vault cannot be unlocked, the new session is ended
/// again (best effort) so no unused session stays on the server.
async fn finish_or_sign_out<T: Transport>(
    client: &ServerClient<T>,
    unlock: Unlock,
    session: Session,
) -> Result<SignedIn, SyncError> {
    let refresh = session.refresh_token.clone();
    match finish(client, unlock, session).await {
        Ok(s) => Ok(s),
        Err(e) => {
            let _ = client.logout(refresh.expose()).await;
            Err(e)
        }
    }
}

/// Finishes a sign-in with a 6-digit code or a recovery code. When the
/// code is refused the pending sign-in comes back with the error, so the
/// user can try another code (until the server ends the challenge); `None`
/// means start over.
pub async fn complete_totp<T: Transport>(
    client: &ServerClient<T>,
    pending: PendingSignIn,
    code: &str,
) -> Result<SignedIn, (SyncError, Option<PendingSignIn>)> {
    let req = TotpLoginRequest {
        challenge: pending.challenge.expose().to_string(),
        code: code.trim().to_string(),
    };
    let tokens = match client.login_totp(&req).await {
        Ok(LoginResponse::Ok(t)) => t,
        Ok(_) => {
            return Err((
                SyncError::Protocol("unexpected sign-in step".into()),
                Some(pending),
            ));
        }
        Err(e) => return Err(retry_or_start_over(e, pending)),
    };
    let session = Session::from_tokens(tokens, unix_now());
    // The session exists now; a failure to unlock cannot be retried with
    // another code.
    let PendingSignIn { unlock, .. } = pending;
    finish_or_sign_out(client, *unlock, session)
        .await
        .map_err(|e| (e, None))
}

/// Starts two-factor setup during sign-in (the server requires it): the
/// secret and `otpauth://` URL to show as a QR code.
pub async fn start_totp_setup<T: Transport>(
    client: &ServerClient<T>,
    pending: &PendingSignIn,
) -> Result<TotpSetupResponse, SyncError> {
    let req = TotpSetupRequest {
        challenge: Some(pending.challenge.expose().to_string()),
        current_auth_key: None,
    };
    client.totp_setup(None, &req).await
}

/// Confirms two-factor setup during sign-in with a code from the
/// authenticator app. Returns the session and the one-time recovery codes
/// (show them once).
pub async fn confirm_totp_setup<T: Transport>(
    client: &ServerClient<T>,
    pending: PendingSignIn,
    code: &str,
) -> Result<(SignedIn, Vec<String>), (SyncError, Option<PendingSignIn>)> {
    let req = TotpConfirmRequest {
        code: code.trim().to_string(),
        challenge: Some(pending.challenge.expose().to_string()),
    };
    let res = match client.totp_confirm(None, &req).await {
        Ok(r) => r,
        Err(e) => return Err(retry_or_start_over(e, pending)),
    };
    let Some(tokens) = res.tokens else {
        return Err((
            SyncError::Protocol("two-factor was set up but no session was started".into()),
            None,
        ));
    };
    let session = Session::from_tokens(tokens, unix_now());
    let PendingSignIn { unlock, .. } = pending;
    finish_or_sign_out(client, *unlock, session)
        .await
        .map(|s| (s, res.recovery_codes))
        .map_err(|e| (e, None))
}

/// Starts two-factor setup for a signed-in account (Settings). The server
/// wants the current auth key as well as the access token, so a stolen
/// access token alone cannot enroll a second factor; the key is derived
/// from `password` and the account's header (one Argon2 run).
pub async fn start_totp_setup_signed_in<T: Transport>(
    client: &ServerClient<T>,
    session: &Session,
    password: &str,
    header: &VaultHeader,
) -> Result<TotpSetupResponse, SyncError> {
    client.check_kdf(&header.kdf)?;
    let pw = Zeroizing::new(password.to_string());
    let h = header.clone();
    let key = blocking(move || auth_key_for(&pw, &h)).await??;
    let req = TotpSetupRequest {
        challenge: None,
        current_auth_key: Some(auth_b64(&key)),
    };
    client
        .totp_setup(Some(session.access_token.expose()), &req)
        .await
}

/// Confirms two-factor setup for a signed-in account; returns the one-time
/// recovery codes.
pub async fn confirm_totp_setup_signed_in<T: Transport>(
    client: &ServerClient<T>,
    session: &Session,
    code: &str,
) -> Result<Vec<String>, SyncError> {
    let req = TotpConfirmRequest {
        code: code.trim().to_string(),
        challenge: None,
    };
    let res = client
        .totp_confirm(Some(session.access_token.expose()), &req)
        .await?;
    Ok(res.recovery_codes)
}

/// Refreshes the access token when it is about to expire. The refresh
/// token is rotated: after `Refreshed`, store `session.refresh_token`.
/// A refused refresh token means the device was signed out.
pub async fn refresh_if_needed<T: Transport>(
    client: &ServerClient<T>,
    session: &mut Session,
    now: u64,
) -> Result<RefreshOutcome, SyncError> {
    if !session.needs_refresh(now) {
        return Ok(RefreshOutcome::Fresh);
    }
    match client.refresh(session.refresh_token.expose()).await {
        Ok(tokens) => {
            *session = Session::from_tokens(tokens, now);
            Ok(RefreshOutcome::Refreshed)
        }
        Err(e) if e.is_signed_out() => Ok(RefreshOutcome::SignedOut),
        Err(e) => Err(e),
    }
}

/// Starts a session from a stored refresh token (after unlocking a server
/// workspace). `Ok(None)`: the server signed this device out.
pub async fn resume_session<T: Transport>(
    client: &ServerClient<T>,
    refresh_token: &Secret,
) -> Result<Option<Session>, SyncError> {
    match client.refresh(refresh_token.expose()).await {
        Ok(tokens) => Ok(Some(Session::from_tokens(tokens, unix_now()))),
        Err(e) if e.is_signed_out() => Ok(None),
        Err(e) => Err(e),
    }
}

/// In a browser, after a reload: the session of the resume cookie and the
/// account's vault header, so the page asks only for the master password
/// (or a passkey) to unlock, not a sign-in and two-factor again.
/// `Ok(None)`: no cookie, or the server no longer knows it.
pub async fn resume_from_cookie<T: Transport>(
    client: &ServerClient<T>,
) -> Result<Option<(Session, VaultHeader)>, SyncError> {
    let session = match client.resume().await? {
        opnterm_proto::ResumeResponse::Resumed(tokens) => Session::from_tokens(tokens, unix_now()),
        opnterm_proto::ResumeResponse::Nothing => return Ok(None),
    };
    let v = client.vault(session.access_token.expose()).await?;
    let header = parse_header(&v)?;
    client.check_kdf(&header.kdf)?;
    Ok(Some((session, header)))
}

/// Signs this device out (revokes its session on the server).
pub async fn logout<T: Transport>(
    client: &ServerClient<T>,
    session: &Session,
) -> Result<(), SyncError> {
    client.logout(session.refresh_token.expose()).await
}
