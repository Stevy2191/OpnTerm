// SPDX-License-Identifier: GPL-3.0-or-later
//! Admin account recovery on the client (see `opnterm_vault::admin_recovery`
//! for the keys and the server's `admin_recovery.rs` for what it stores).
//!
//! - Every account: [`admin_recovery_notice`] says whether the person must
//!   be told (it is on, and this account is not enrolled); after they were
//!   told, [`enroll_admin_recovery`] seals the account key to the server's
//!   public key. [`request_admin_recovery`] asks the admins, before sign-in.
//!   The code an admin hands over is typed where the recovery key goes
//!   (`reset_with_recovery_key`).
//! - Admins: [`admin_recovery_prepare`] makes this admin's identity and
//!   passes the key on to admins who lack it; [`admin_recovery_enable`],
//!   [`admin_recovery_disable`] (with the master password),
//!   [`admin_recovery_approve`] (returns the one-time code to hand over) and
//!   [`admin_recovery_deny`].

use crate::account::{SharedSession, b64, fresh_access, refused_key, verify_password};
use crate::client::ServerClient;
use crate::error::SyncError;
use crate::transport::Transport;
use opnterm_proto::{
    AccountAdminRecovery, AdminEscrowRequest, AdminIdentityKeys, AdminRecoveryApprove,
    AdminRecoveryDisable, AdminRecoveryEnable, AdminRecoveryGrant, AdminRecoveryStatus, B64,
    RecoveryRequestRow, RecoveryStartRequest, normalize_email, paths,
};
use opnterm_vault::admin_recovery::{
    KeyPair, fingerprint, grant_to, hand_off, new_server_pair, open_grant,
};
use opnterm_vault::{RecoveryKey, UnlockedVault, VaultError, VaultHeader};

/// What the person is told before their client enrolls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminRecoveryNotice {
    pub public_key: [u8; 32],
    /// To compare with what the admin sees (Admin > Recovery).
    pub fingerprint: String,
}

fn key32(b: &B64) -> Result<[u8; 32], SyncError> {
    b.as_bytes()
        .try_into()
        .map_err(|_| SyncError::Protocol("a key of the wrong length".into()))
}

fn vault_err(e: VaultError) -> SyncError {
    SyncError::Vault(e)
}

/// `Some` when admin recovery is on and this account is not enrolled: tell
/// the person, then [`enroll_admin_recovery`]. `None` from a server that
/// predates it.
pub async fn admin_recovery_notice<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Option<AdminRecoveryNotice>, SyncError> {
    let access = fresh_access(client, shared).await?;
    let r: Result<AccountAdminRecovery, SyncError> = client
        .admin_recovery_get(access.expose(), paths::ACCOUNT_ADMIN_RECOVERY)
        .await;
    let s = match shared.note(r) {
        Ok(s) => s,
        // An older server.
        Err(e) if e.code() == Some(opnterm_proto::ErrorCode::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    match (s.on, s.enrolled, s.public_key) {
        (true, false, Some(k)) => {
            let public_key = key32(&k)?;
            Ok(Some(AdminRecoveryNotice {
                fingerprint: fingerprint(&public_key),
                public_key,
            }))
        }
        _ => Ok(None),
    }
}

/// Seals this account's key to the server's public key (the person was
/// told, with this notice).
pub async fn enroll_admin_recovery<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    notice: &AdminRecoveryNotice,
) -> Result<(), SyncError> {
    let req = AdminEscrowRequest {
        public_key: B64(notice.public_key.to_vec()),
        escrow: B64(vault
            .admin_escrow(&notice.public_key, shared.user().id)
            .map_err(vault_err)?),
        recovery_auth: B64(vault.recovery_auth().as_bytes().to_vec()),
    };
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .admin_recovery_send(
                Some(access.expose()),
                true,
                paths::ACCOUNT_ADMIN_RECOVERY,
                &req,
            )
            .await,
    )
}

/// Asks the server's admins to restore the account with this address.
/// Says nothing about whether it has one.
pub async fn request_admin_recovery<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
) -> Result<(), SyncError> {
    let email = normalize_email(email).ok_or(SyncError::BadEmail)?;
    client
        .admin_recovery_send(
            None,
            false,
            paths::RECOVERY_REQUEST,
            &RecoveryStartRequest { email },
        )
        .await
}

async fn status<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<AdminRecoveryStatus, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .admin_recovery_get(access.expose(), paths::ADMIN_RECOVERY)
            .await,
    )
}

async fn send<T: Transport, B: serde::Serialize>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    path: &str,
    put: bool,
    body: &B,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(
        client
            .admin_recovery_send(Some(access.expose()), put, path, body)
            .await,
    )
}

/// This admin's identity, opened.
fn identity(vault: &UnlockedVault, s: &AdminRecoveryStatus) -> Result<KeyPair, SyncError> {
    let i = s
        .identity
        .as_ref()
        .ok_or(SyncError::Protocol("no admin identity".into()))?;
    vault
        .open_admin_identity(i.sealed.as_bytes())
        .map_err(vault_err)
}

/// The server's recovery key pair, opened from this admin's copy.
fn server_key(vault: &UnlockedVault, s: &AdminRecoveryStatus) -> Result<KeyPair, SyncError> {
    let grant = s.grant.as_ref().ok_or(SyncError::Protocol(
        "this admin does not hold the recovery key yet".into(),
    ))?;
    let pair = open_grant(&identity(vault, s)?, grant.as_bytes()).map_err(vault_err)?;
    // The copy must be of the key the server says is in use.
    if s.public_key.as_ref().map(|k| k.as_bytes()) != Some(&pair.public()[..]) {
        return Err(SyncError::Protocol(
            "this admin's copy of the recovery key is not the server's key".into(),
        ));
    }
    Ok(pair)
}

/// Run when an admin opens the recovery settings: makes this admin's
/// identity if it has none, and, holding the key, gives a copy to the
/// admins who lack it. Returns the state after.
pub async fn admin_recovery_prepare<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
) -> Result<AdminRecoveryStatus, SyncError> {
    let mut s = status(client, shared).await?;
    if s.identity.is_none() {
        let (pair, sealed) = vault.new_admin_identity();
        let keys = AdminIdentityKeys {
            public_key: B64(pair.public().to_vec()),
            sealed: B64(sealed),
        };
        send(client, shared, paths::ADMIN_RECOVERY_IDENTITY, true, &keys).await?;
        s = status(client, shared).await?;
    }
    if s.on && s.grant.is_some() && !s.without_key.is_empty() {
        let server = server_key(vault, &s)?;
        for a in s.without_key.clone() {
            let grant = grant_to(&server, &key32(&a.public_key)?).map_err(vault_err)?;
            let req = AdminRecoveryGrant {
                user_id: a.user_id,
                grant: B64(grant),
            };
            send(client, shared, paths::ADMIN_RECOVERY_GRANT, false, &req).await?;
        }
        s = status(client, shared).await?;
    }
    Ok(s)
}

/// Turns admin recovery on (the master password, checked here and by the
/// server): a new recovery key pair, held by this admin; this account is
/// enrolled at once.
pub async fn admin_recovery_enable<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
) -> Result<(), SyncError> {
    let (vault, auth) = verify_password(client, header, password).await?;
    let s = admin_recovery_prepare(client, shared, &vault).await?;
    let id = s
        .identity
        .as_ref()
        .ok_or(SyncError::Protocol("no admin identity".into()))?;
    let on = new_server_pair(&key32(&id.public_key)?).map_err(vault_err)?;
    let req = AdminRecoveryEnable {
        current_auth_key: b64(&auth),
        public_key: B64(on.public.to_vec()),
        grant: B64(on.grant),
    };
    send(client, shared, paths::ADMIN_RECOVERY_ENABLE, false, &req)
        .await
        .map_err(refused_key)?;
    let notice = AdminRecoveryNotice {
        public_key: on.public,
        fingerprint: fingerprint(&on.public),
    };
    enroll_admin_recovery(client, shared, &vault, &notice).await
}

/// Turns it off: the key, every copy and every escrow are deleted.
pub async fn admin_recovery_disable<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
) -> Result<(), SyncError> {
    let (_, auth) = verify_password(client, header, password).await?;
    let req = AdminRecoveryDisable {
        current_auth_key: b64(&auth),
    };
    send(client, shared, paths::ADMIN_RECOVERY_DISABLE, false, &req)
        .await
        .map_err(refused_key)
}

/// Approves a request: opens the account's escrow here and seals its key
/// under a new one-time code, which is returned to show the admin once (to
/// hand to the person after checking it is them). Usable for 24 hours.
pub async fn admin_recovery_approve<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    request: &RecoveryRequestRow,
) -> Result<RecoveryKey, SyncError> {
    let s = status(client, shared).await?;
    let server = server_key(vault, &s)?;
    let escrow = request
        .escrow
        .as_ref()
        .ok_or(SyncError::Protocol("the request has no escrow".into()))?;
    let (code, sealed, proof) =
        hand_off(&server, request.user_id, escrow.as_bytes()).map_err(vault_err)?;
    let req = AdminRecoveryApprove {
        handoff: B64(sealed),
        recovery_auth: B64(proof.as_bytes().to_vec()),
    };
    let path = format!("/v1/admin/recovery/requests/{}/approve", request.id);
    send(client, shared, &path, false, &req).await?;
    Ok(code)
}

pub async fn admin_recovery_deny<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    request: uuid::Uuid,
) -> Result<(), SyncError> {
    let path = format!("/v1/admin/recovery/requests/{request}/deny");
    send(client, shared, &path, false, &serde_json::json!({})).await
}
