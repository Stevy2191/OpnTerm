// SPDX-License-Identifier: GPL-3.0-or-later
//! Sign-in passkeys (#70), from any passkey manager. The passkey proves
//! who signs in, and the server counts it as two factors (it asks for the
//! person to be verified). It opens nothing: the vault still needs the
//! master password, so a passkey sign-in ends signed in and locked, like a
//! session resumed after a reload.
//!
//! The WebAuthn calls themselves (`navigator.credentials`) are the web
//! page's; these are the server calls around them.

use opnterm_proto::{
    B64, DeviceUnlockEnrollRequest, DeviceUnlockOpenRequest, LoginResponse, PasskeyAddRequest,
    PasskeyAnswer, PasskeyCreateOptions, PasskeyInfo, PasskeyLoginOptions, PasskeyLoginRequest,
};
use opnterm_vault::{ServerKeys, VaultHeader};
use zeroize::Zeroizing;

use crate::account::{SharedSession, b64, fresh_access, refused_key, verify_password};
use crate::client::ServerClient;
use crate::flows::{Session, parse_header};
use crate::transport::Transport;
use crate::{SyncError, unix_now};

/// The passkey's answer to a sign-in, as the browser gave it.
#[derive(Clone, Debug)]
pub struct PasskeyAssertion {
    pub credential_id: Vec<u8>,
    pub client_data_json: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
}

impl PasskeyAssertion {
    fn wire(self) -> PasskeyAnswer {
        PasskeyAnswer {
            credential_id: B64(self.credential_id),
            client_data_json: B64(self.client_data_json),
            authenticator_data: B64(self.authenticator_data),
            signature: B64(self.signature),
        }
    }
}

/// A new passkey, as the browser gave it.
#[derive(Clone, Debug)]
pub struct NewPasskey {
    pub client_data_json: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

/// The challenge for a sign-in with a passkey.
pub async fn passkey_sign_in_start<T: Transport>(
    client: &ServerClient<T>,
) -> Result<PasskeyLoginOptions, SyncError> {
    client.passkey_login_start().await
}

/// What a passkey sign-in gives: the session, the account's vault header
/// (for unlocking), and the server's part of this device's passkey unlock
/// when `device_unlock` named one this passkey set up (#91).
pub struct PasskeySignIn {
    pub session: Session,
    pub header: VaultHeader,
    pub device_unlock_secret: Option<Zeroizing<Vec<u8>>>,
}

/// Signs in with the passkey's answer.
pub async fn passkey_sign_in<T: Transport>(
    client: &ServerClient<T>,
    answer: PasskeyAssertion,
    device_name: &str,
    device_unlock: Option<uuid::Uuid>,
) -> Result<PasskeySignIn, SyncError> {
    let req = PasskeyLoginRequest {
        credential_id: B64(answer.credential_id),
        client_data_json: B64(answer.client_data_json),
        authenticator_data: B64(answer.authenticator_data),
        signature: B64(answer.signature),
        device_name: device_name.to_string(),
        device_unlock,
    };
    let mut tokens = match client.passkey_login(&req).await? {
        LoginResponse::Ok(t) => t,
        _ => {
            return Err(SyncError::Protocol(
                "the server asked for another sign-in step after the passkey".into(),
            ));
        }
    };
    let device_unlock_secret = tokens
        .device_unlock_secret
        .take()
        .map(|s| Zeroizing::new(s.0));
    let session = Session::from_tokens(tokens, unix_now());
    let v = client.vault(session.access_token.expose()).await?;
    let header = parse_header(&v)?;
    client.check_kdf(&header.kdf)?;
    Ok(PasskeySignIn {
        session,
        header,
        device_unlock_secret,
    })
}

/// The challenge for a sign-in passkey's answer that sets up or opens this
/// device's passkey unlock (#91).
pub async fn device_unlock_start<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<PasskeyLoginOptions, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.device_unlock_start(access.expose()).await)
}

/// Sets up passkey unlock on this device: `keys` are the master
/// password's (checked against the account's header already), and the
/// passkey that answered is the one that will release the server's part.
/// The id and the server's part.
pub async fn device_unlock_enroll<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    keys: &ServerKeys,
    answer: PasskeyAssertion,
) -> Result<(uuid::Uuid, Zeroizing<Vec<u8>>), SyncError> {
    let req = DeviceUnlockEnrollRequest {
        current_auth_key: b64(&keys.auth),
        answer: answer.wire(),
    };
    let access = fresh_access(client, shared).await?;
    match shared.note(client.device_unlock_enroll(access.expose(), &req).await) {
        Ok(r) => Ok((r.id, Zeroizing::new(r.secret.0))),
        Err(e) => Err(refused_key(e)),
    }
}

/// The server's part of this device's passkey unlock, with an answer from
/// the passkey it was set up with.
pub async fn device_unlock_open<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
    answer: PasskeyAssertion,
) -> Result<Zeroizing<Vec<u8>>, SyncError> {
    let req = DeviceUnlockOpenRequest {
        answer: answer.wire(),
    };
    let access = fresh_access(client, shared).await?;
    let r = shared.note(client.device_unlock_open(access.expose(), id, &req).await)?;
    Ok(Zeroizing::new(r.secret.0))
}

/// Removes this device's passkey unlock from the server.
pub async fn device_unlock_remove<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.device_unlock_remove(access.expose(), id).await)
}

/// The account's sign-in passkeys.
pub async fn passkeys<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Vec<PasskeyInfo>, SyncError> {
    let access = fresh_access(client, shared).await?;
    Ok(shared
        .note(client.passkeys(access.expose()).await)?
        .passkeys)
}

/// What the browser needs to make a new sign-in passkey. Checks the master
/// password first (on this device: a wrong one sends nothing), so the
/// passkey manager is not asked for a passkey that can't be added.
pub async fn add_passkey_start<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
) -> Result<PasskeyCreateOptions, SyncError> {
    verify_password(client, header, password).await?;
    let access = fresh_access(client, shared).await?;
    shared.note(client.passkey_add_start(access.expose()).await)
}

/// Adds the new passkey; the master password proves it is the account's
/// owner adding a way in.
pub async fn add_passkey<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    header: &VaultHeader,
    password: &str,
    name: &str,
    passkey: NewPasskey,
) -> Result<Vec<PasskeyInfo>, SyncError> {
    let (_vault, key) = verify_password(client, header, password).await?;
    let req = PasskeyAddRequest {
        current_auth_key: b64(&key),
        name: name.to_string(),
        client_data_json: B64(passkey.client_data_json),
        attestation_object: B64(passkey.attestation_object),
    };
    let access = fresh_access(client, shared).await?;
    match shared.note(client.passkey_add(access.expose(), &req).await) {
        Ok(r) => Ok(r.passkeys),
        Err(e) => Err(refused_key(e)),
    }
}

pub async fn remove_passkey<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: uuid::Uuid,
) -> Result<Vec<PasskeyInfo>, SyncError> {
    let access = fresh_access(client, shared).await?;
    Ok(shared
        .note(client.passkey_remove(access.expose(), id).await)?
        .passkeys)
}
