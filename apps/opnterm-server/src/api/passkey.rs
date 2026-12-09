// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sign-in passkeys (#70), from any passkey manager: no PRF is needed,
//! because the passkey only proves who signs in. The vault stays locked
//! until the master password (or a PRF passkey in that browser) opens it.
//!
//! A passkey sign-in counts as two factors: the server asks for user
//! verification (fingerprint, face, PIN) and refuses an answer without it.
//! Adding a passkey takes the master password, so a browser left signed in
//! can't add a lasting way into the account.
//!
//! Passkey unlock on a device (#91), for passkey managers without PRF
//! (Bitwarden): the device seals the vault keys under a key made of two
//! parts, one only it keeps and one the server keeps here
//! (`device_unlocks`), handed out only with a valid answer from the
//! passkey it was set up with: at a passkey sign-in naming the device, or
//! on the lock screen. Neither part alone opens anything. Setting it up
//! takes the master password; changing the password, removing the passkey
//! or an admin turning it off removes it.
//!
//! Unlock with the account (opt-in, off unless an admin allows it, and
//! only with a sessions key): the client seals the vault keys under a
//! random part and gives both to the server, which keeps the part sealed
//! under its sessions key (`account_unlocks`). Any passkey sign-in to the
//! account, or a passkey's answer on the lock screen, releases them, on
//! any browser. The server can then open that vault: whoever has its
//! database and its sessions key can too. Turning it on takes the master
//! password; changing the password, turning it off, or an admin turning
//! it off for the server removes it.

use super::auth::{device_name, start_session, tokens, user_by_id};
use super::backup::reauth;
use super::{ApiJson, AuthUser, ClientIp, State, settle};
use crate::limit::{self, Key};
use crate::webauthn::{self, Refused, Site};
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::{
    AccountUnlockEnrollRequest, AccountUnlockOpenRequest, AccountUnlockSecret, AccountUnlockStatus,
    B64, DeviceUnlockEnrollRequest, DeviceUnlockOpenRequest, DeviceUnlockSecret, Empty, ErrorCode,
    LoginResponse, PASSKEY_NAME_MAX, PasskeyAddRequest, PasskeyAnswer, PasskeyCreateOptions,
    PasskeyInfo, PasskeyLoginOptions, PasskeyLoginRequest, PasskeysResponse,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

/// How long a challenge is good for (seconds), and the browser's timeout.
const CHALLENGE_TTL: i64 = 5 * 60;
const TIMEOUT_MS: u32 = 3 * 60 * 1000;
/// Live sign-in challenges kept at once (anyone may ask for one).
const MAX_LIVE_CHALLENGES: i64 = 1000;
/// Passkeys per account.
const MAX_PASSKEYS: i64 = 20;

const KIND_LOGIN: &str = "login";
const KIND_ADD: &str = "add";
const KIND_UNLOCK: &str = "unlock";

/// The admin's switch for passkey unlock on devices (on unless turned off).
pub(crate) const DEVICE_UNLOCK_SETTING: &str = "device_unlock";
/// Devices set up for passkey unlock per account (the oldest goes first).
const MAX_DEVICE_UNLOCKS: i64 = 20;

/// The admin's switch for unlocking with the account: off unless turned on.
pub(crate) const ACCOUNT_UNLOCK_SETTING: &str = "account_unlock";

pub(crate) fn account_unlock_on(c: &Connection) -> Result<bool, AppError> {
    crate::db::get_setting_or(c, ACCOUNT_UNLOCK_SETTING, false)
}

/// The sealing context of an account's part (also used to seal it again
/// when the sessions key changes).
pub(crate) const ACCOUNT_UNLOCK_CONTEXT: &str = "account-unlock";

fn account_context(uid: &str) -> String {
    format!("{ACCOUNT_UNLOCK_CONTEXT}:{uid}")
}

/// What opens the account's vault, its use noted: `None` when it is off
/// (for the account, or for the server), or the sessions key can't open
/// the part.
fn release_account(
    tx: &Connection,
    state: &State,
    uid: &str,
    now: i64,
) -> Result<Option<AccountUnlockSecret>, AppError> {
    let Some(key) = state.sessions_key.as_ref() else {
        return Ok(None);
    };
    if !account_unlock_on(tx)? {
        return Ok(None);
    }
    let row: Option<(Vec<u8>, Vec<u8>)> = tx
        .query_row(
            "SELECT part, sealed FROM account_unlocks WHERE id = ?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((part, sealed)) = row else {
        return Ok(None);
    };
    let Some(part) = key.open_data(&account_context(uid), &part) else {
        tracing::warn!("an account's unlock could not be opened with the sessions key");
        return Ok(None);
    };
    tx.execute(
        "UPDATE account_unlocks SET last_used = ?2 WHERE id = ?1",
        params![uid, now],
    )?;
    Ok(Some(AccountUnlockSecret {
        part: B64(part.to_vec()),
        sealed: B64(sealed),
    }))
}

pub(crate) fn device_unlock_on(c: &Connection) -> Result<bool, AppError> {
    crate::db::get_setting_or(c, DEVICE_UNLOCK_SETTING, true)
}

fn site(state: &State) -> Result<Site, AppError> {
    Site::from_public_url(&state.public_url).ok_or(AppError::bad_request(
        "passkeys need the server's address to be HTTPS (or localhost)",
    ))
}

/// A new challenge of `kind`: its random bytes.
fn new_challenge(
    c: &Connection,
    kind: &str,
    uid: Option<&str>,
    now: i64,
) -> Result<Vec<u8>, AppError> {
    c.execute("DELETE FROM webauthn_challenges WHERE expires <= ?1", [now])?;
    let live: i64 = c.query_row(
        "SELECT COUNT(*) FROM webauthn_challenges WHERE kind = ?1",
        [kind],
        |r| r.get(0),
    )?;
    if live >= MAX_LIVE_CHALLENGES {
        return Err(AppError::RateLimited(30));
    }
    let bytes = crate::crypto::random_bytes::<32>().to_vec();
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    c.execute(
        "INSERT INTO webauthn_challenges (challenge_hash, kind, user_id, expires)
         VALUES (?1, ?2, ?3, ?4)",
        params![&hash[..], kind, uid, now + CHALLENGE_TTL],
    )?;
    Ok(bytes)
}

/// Uses up the challenge the client data names: `true` when it was live,
/// of `kind`, and (for a new passkey) this account's.
fn take_challenge(
    c: &Connection,
    challenge: &[u8],
    kind: &str,
    uid: Option<&str>,
    now: i64,
) -> Result<bool, AppError> {
    let hash: [u8; 32] = Sha256::digest(challenge).into();
    let n = c.execute(
        "DELETE FROM webauthn_challenges
         WHERE challenge_hash = ?1 AND kind = ?2 AND user_id IS ?3 AND expires > ?4",
        params![&hash[..], kind, uid, now],
    )?;
    Ok(n == 1)
}

fn refused(r: Refused) -> AppError {
    match r {
        Refused::Format(what) => {
            tracing::debug!("passkey answer refused: malformed {what}");
            AppError::bad_request("the passkey's answer is not valid")
        }
        Refused::Check(what) => {
            tracing::debug!("passkey answer refused: {what}");
            AppError::code(ErrorCode::InvalidCredentials)
        }
    }
}

/// `POST /v1/login/passkey/start`.
pub async fn login_start(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(_): ApiJson<Empty>,
) -> Result<Json<PasskeyLoginOptions>, AppError> {
    let site = site(&state)?;
    let challenge = state
        .db
        .call(move |c| {
            let now = now();
            limit::reserve(c, &[Key::Prelogin(ip)], now)?;
            new_challenge(c, KIND_LOGIN, None, now)
        })
        .await?;
    Ok(Json(PasskeyLoginOptions {
        challenge: B64(challenge),
        rp_id: site.rp_id,
        timeout_ms: TIMEOUT_MS,
    }))
}

/// A sign-in passkey's row.
struct Stored {
    id: String,
    uid: String,
    public_key: Vec<u8>,
    sign_count: u32,
}

/// `POST /v1/login/passkey`: checks the passkey's answer and starts a
/// session. Two-factor is not asked: the person was verified.
pub async fn login(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<PasskeyLoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let site = site(&state)?;
    let device = device_name(&req.device_name);
    let reserved = state
        .db
        .call(move |c| limit::reserve(c, &[Key::Ip(ip)], now()))
        .await?;
    let held = reserved.clone();
    let st = state.clone();
    let outcome = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let challenge =
                webauthn::client_data_challenge(&req.client_data_json.0, "webauthn.get", &site)
                    .map_err(refused)?;
            if !take_challenge(&tx, &challenge, KIND_LOGIN, None, now)? {
                // Expired or used: commit so it can't be tried again.
                tx.commit()?;
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            tx.commit()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let stored = check_answer(
                &tx,
                &site,
                &PasskeyAnswer {
                    credential_id: req.credential_id,
                    client_data_json: req.client_data_json,
                    authenticator_data: req.authenticator_data,
                    signature: req.signature,
                },
                now,
            )?;
            let user = user_by_id(&tx, &stored.uid)?
                .ok_or(AppError::code(ErrorCode::InvalidCredentials))?;
            if user.disabled {
                return Err(AppError::code(ErrorCode::AccountDisabled));
            }
            if user.pending_until.is_some() {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            limit::release(&tx, &reserved)?;
            limit::clear_account(&tx, &user.info.email)?;
            // This device's passkey unlock, when it was set up with this
            // passkey; anything else is simply not released.
            let secret = match req.device_unlock {
                Some(id) if device_unlock_on(&tx)? => {
                    release(&tx, &id.to_string(), &stored.uid, now)?
                        .filter(|(passkey, _)| *passkey == stored.id)
                        .map(|(_, secret)| secret)
                }
                _ => None,
            };
            let account = release_account(&tx, &st, &stored.uid, now)?;
            let (sid, refresh) = start_session(&tx, &stored.uid, &device, now)?;
            crate::notify::signed_in(&tx, &stored.uid, &device)?;
            tx.commit()?;
            Ok((user.info, sid, refresh, secret, account))
        })
        .await;
    let (user, sid, refresh, secret, account) = settle(&state, &held, outcome).await?;
    crate::notify::wake(&state);
    tracing::info!(
        "signed in with a passkey{}{}",
        if secret.is_some() {
            "; device unlock released"
        } else {
            ""
        },
        if account.is_some() {
            "; account unlock released"
        } else {
            ""
        }
    );
    let mut t = tokens(&state, user, sid, refresh);
    t.device_unlock_secret = secret.map(B64);
    t.account_unlock = account;
    Ok(Json(LoginResponse::Ok(t)))
}

/// Checks a sign-in passkey's answer, its challenge already taken: the
/// passkey it came from, its signature counter moved on.
fn check_answer(
    tx: &Connection,
    site: &Site,
    answer: &PasskeyAnswer,
    now: i64,
) -> Result<Stored, AppError> {
    let stored = tx
        .query_row(
            "SELECT id, user_id, public_key, sign_count FROM passkeys
             WHERE credential_id = ?1",
            [&answer.credential_id.0],
            |r| {
                Ok(Stored {
                    id: r.get(0)?,
                    uid: r.get(1)?,
                    public_key: r.get(2)?,
                    sign_count: r.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or(AppError::code(ErrorCode::InvalidCredentials))?;
    let data = webauthn::auth_data(&answer.authenticator_data.0, site).map_err(refused)?;
    let key = webauthn::public_key(&stored.public_key).map_err(refused)?;
    webauthn::verify(
        &key,
        &answer.authenticator_data.0,
        &answer.client_data_json.0,
        &answer.signature.0,
    )
    .map_err(refused)?;
    if !webauthn::counter_ok(stored.sign_count, data.sign_count) {
        tracing::warn!("a passkey's signature counter went back: refused (copied key?)");
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    tx.execute(
        "UPDATE passkeys SET sign_count = ?2, last_used = ?3 WHERE id = ?1",
        params![stored.id, data.sign_count, now],
    )?;
    Ok(stored)
}

/// A device unlock of the account: the passkey it was set up with and the
/// server's part, its use noted. `None`: there is none (removed).
fn release(
    tx: &Connection,
    id: &str,
    uid: &str,
    now: i64,
) -> Result<Option<(String, Vec<u8>)>, AppError> {
    let row: Option<(String, Vec<u8>)> = tx
        .query_row(
            "SELECT passkey_id, secret FROM device_unlocks WHERE id = ?1 AND user_id = ?2",
            params![id, uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if row.is_some() {
        tx.execute(
            "UPDATE device_unlocks SET last_used = ?2 WHERE id = ?1",
            params![id, now],
        )?;
    }
    Ok(row)
}

fn unlock_off() -> AppError {
    AppError::bad_request("an admin turned passkey unlock off on this server")
}

/// Takes a challenge for a device unlock and checks the answer: the
/// account's passkey that answered.
async fn unlock_answer(
    state: &State,
    uid: &str,
    answer: PasskeyAnswer,
) -> Result<(Site, PasskeyAnswer), AppError> {
    unlock_answer_for(state, uid, answer, device_unlock_on).await
}

/// As [`unlock_answer`], with the switch that must be on.
async fn unlock_answer_for(
    state: &State,
    uid: &str,
    answer: PasskeyAnswer,
    on: fn(&Connection) -> Result<bool, AppError>,
) -> Result<(Site, PasskeyAnswer), AppError> {
    let site = site(state)?;
    let challenge =
        webauthn::client_data_challenge(&answer.client_data_json.0, "webauthn.get", &site)
            .map_err(refused)?;
    let uid = uid.to_string();
    state
        .db
        .call(move |c| {
            if !on(c)? {
                return Err(unlock_off());
            }
            if !take_challenge(c, &challenge, KIND_UNLOCK, Some(&uid), now())? {
                return Err(AppError::bad_request(
                    "the passkey took too long; try again",
                ));
            }
            Ok(())
        })
        .await?;
    Ok((site, answer))
}

/// `POST /v1/account/device-unlocks/start`.
pub async fn unlock_start(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(_): ApiJson<Empty>,
) -> Result<Json<PasskeyLoginOptions>, AppError> {
    let site = site(&state)?;
    let uid = user.uid.clone();
    let challenge = state
        .db
        .call(move |c| {
            if !device_unlock_on(c)? && !account_unlock_on(c)? {
                return Err(unlock_off());
            }
            new_challenge(c, KIND_UNLOCK, Some(&uid), now())
        })
        .await?;
    Ok(Json(PasskeyLoginOptions {
        challenge: B64(challenge),
        rp_id: site.rp_id,
        timeout_ms: TIMEOUT_MS,
    }))
}

/// The answer came from another account's passkey (or an unknown one).
fn not_this_account() -> AppError {
    AppError::bad_request("that passkey is not one of this account's sign-in passkeys")
}

/// `POST /v1/account/device-unlocks`: sets up passkey unlock on a device,
/// after the master password and an answer from the passkey that will
/// release it.
pub async fn unlock_enroll(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<DeviceUnlockEnrollRequest>,
) -> Result<Json<DeviceUnlockSecret>, AppError> {
    reauth(&state, ip, &user.uid, &user.email, &req.current_auth_key).await?;
    let (site, answer) = unlock_answer(&state, &user.uid, req.answer).await?;
    let uid = user.uid.clone();
    let (id, secret) = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let stored = check_answer(&tx, &site, &answer, now).map_err(|_| not_this_account())?;
            if stored.uid != uid {
                return Err(not_this_account());
            }
            // The oldest goes when there are too many.
            tx.execute(
                "DELETE FROM device_unlocks WHERE id IN (
                     SELECT id FROM device_unlocks WHERE user_id = ?1
                     ORDER BY created DESC, rowid DESC LIMIT -1 OFFSET ?2)",
                params![uid, MAX_DEVICE_UNLOCKS - 1],
            )?;
            let id = uuid::Uuid::new_v4();
            let secret = crate::crypto::random_bytes::<32>().to_vec();
            tx.execute(
                "INSERT INTO device_unlocks (id, user_id, passkey_id, secret, created)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id.to_string(), uid, stored.id, secret, now],
            )?;
            tx.commit()?;
            Ok((id, secret))
        })
        .await?;
    tracing::info!("passkey unlock set up on a device");
    crate::notify::event(
        &state,
        &user.uid,
        opnterm_proto::notify::Kind::Device,
        "A device can now unlock your vault with a passkey".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(DeviceUnlockSecret {
        id,
        secret: B64(secret),
    }))
}

/// `POST /v1/account/device-unlocks/{id}/open`: the server's part again,
/// for the lock screen, with an answer from the passkey it was set up
/// with.
pub async fn unlock_open(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<DeviceUnlockOpenRequest>,
) -> Result<Json<DeviceUnlockSecret>, AppError> {
    let parsed = uuid::Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    let (site, answer) = unlock_answer(&state, &user.uid, req.answer).await?;
    let uid = user.uid.clone();
    let secret = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Gone (password changed, passkey removed, turned off): said
            // first, so the device forgets it whichever passkey answered.
            let (passkey, secret) =
                release(&tx, &id, &uid, now)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            let stored = check_answer(&tx, &site, &answer, now).map_err(|_| not_this_account())?;
            if stored.uid != uid {
                return Err(not_this_account());
            }
            if passkey != stored.id {
                return Err(AppError::bad_request(
                    "that is not the passkey this browser's unlock was set up with",
                ));
            }
            tx.commit()?;
            Ok(secret)
        })
        .await?;
    Ok(Json(DeviceUnlockSecret {
        id: parsed,
        secret: B64(secret),
    }))
}

/// `DELETE /v1/account/device-unlocks/{id}` (turning it off, signing out).
pub async fn unlock_remove(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    state
        .db
        .call(move |c| {
            c.execute(
                "DELETE FROM device_unlocks WHERE id = ?1 AND user_id = ?2",
                params![id, user.uid],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

fn account_unlock_off() -> AppError {
    AppError::bad_request("unlocking with the account is not allowed on this server")
}

/// `GET /v1/account/account-unlock`.
pub async fn account_unlock_status(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<AccountUnlockStatus>, AppError> {
    let uid = user.uid.clone();
    let since: Option<i64> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT created FROM account_unlocks WHERE id = ?1",
                [&uid],
                |r| r.get(0),
            )
            .optional()?)
        })
        .await?;
    Ok(Json(AccountUnlockStatus {
        on: since.is_some(),
        since,
    }))
}

/// `POST /v1/account/account-unlock`: turns it on (the master password's
/// auth key, once).
pub async fn account_unlock_enroll(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<AccountUnlockEnrollRequest>,
) -> Result<Json<AccountUnlockStatus>, AppError> {
    let Some(key) = state.sessions_key.as_ref() else {
        return Err(account_unlock_off());
    };
    if req.part.0.len() != 32 || req.sealed.0.is_empty() || req.sealed.0.len() > 4096 {
        return Err(AppError::bad_request("not an account unlock"));
    }
    reauth(&state, ip, &user.uid, &user.email, &req.current_auth_key).await?;
    let uid = user.uid.clone();
    let part = key.seal_data(&account_context(&uid), &req.part.0);
    let fp = key.fingerprint.clone();
    let now = now();
    state
        .db
        .call(move |c| {
            if !account_unlock_on(c)? {
                return Err(account_unlock_off());
            }
            c.execute(
                "INSERT INTO account_unlocks (id, part, sealed, key_fp, created)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET part = excluded.part,
                     sealed = excluded.sealed, key_fp = excluded.key_fp,
                     created = excluded.created, last_used = NULL",
                params![uid, part, req.sealed.0, fp, now],
            )?;
            Ok(())
        })
        .await?;
    tracing::info!("unlock with the account turned on");
    crate::notify::event(
        &state,
        &user.uid,
        opnterm_proto::notify::Kind::Device,
        "Signing in with a passkey now unlocks your vault".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(AccountUnlockStatus {
        on: true,
        since: Some(now),
    }))
}

/// `POST /v1/account/account-unlock/open`: on the lock screen, with a
/// passkey's answer to a [`unlock_start`] challenge.
pub async fn account_unlock_open(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<AccountUnlockOpenRequest>,
) -> Result<Json<AccountUnlockSecret>, AppError> {
    let (site, answer) =
        unlock_answer_for(&state, &user.uid, req.answer, account_unlock_on).await?;
    let uid = user.uid.clone();
    let st = state.clone();
    let secret = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let stored = check_answer(&tx, &site, &answer, now).map_err(|_| not_this_account())?;
            if stored.uid != uid {
                return Err(not_this_account());
            }
            let secret =
                release_account(&tx, &st, &uid, now)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            tx.commit()?;
            Ok(secret)
        })
        .await?;
    Ok(Json(secret))
}

/// `DELETE /v1/account/account-unlock`.
pub async fn account_unlock_remove(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<Empty>, AppError> {
    let uid = user.uid.clone();
    state
        .db
        .call(move |c| Ok(c.execute("DELETE FROM account_unlocks WHERE id = ?1", [&uid])?))
        .await?;
    crate::notify::event(
        &state,
        &user.uid,
        opnterm_proto::notify::Kind::Device,
        "Signing in with a passkey no longer unlocks your vault".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(Empty {}))
}

fn list(c: &Connection, uid: &str) -> Result<Vec<PasskeyInfo>, AppError> {
    let mut st = c.prepare(
        "SELECT id, name, created, last_used FROM passkeys WHERE user_id = ?1
         ORDER BY created, rowid",
    )?;
    let rows = st.query_map([uid], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, created_at, last_used_at) = row?;
        out.push(PasskeyInfo {
            id: uuid::Uuid::parse_str(&id).map_err(AppError::internal)?,
            name,
            created_at,
            last_used_at,
        });
    }
    Ok(out)
}

/// `GET /v1/account/passkeys`.
pub async fn get_passkeys(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<PasskeysResponse>, AppError> {
    let passkeys = state.db.call(move |c| list(c, &user.uid)).await?;
    Ok(Json(PasskeysResponse { passkeys }))
}

/// `POST /v1/account/passkeys/start`.
pub async fn add_start(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(_): ApiJson<Empty>,
) -> Result<Json<PasskeyCreateOptions>, AppError> {
    let site = site(&state)?;
    let uid = user.uid.clone();
    let (challenge, exclude, name) = state
        .db
        .call(move |c| {
            let now = now();
            let challenge = new_challenge(c, KIND_ADD, Some(&uid), now)?;
            let mut st = c.prepare("SELECT credential_id FROM passkeys WHERE user_id = ?1")?;
            let exclude = st
                .query_map([&uid], |r| r.get::<_, Vec<u8>>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let name: Option<String> =
                c.query_row("SELECT username FROM users WHERE id = ?1", [&uid], |r| {
                    r.get(0)
                })?;
            Ok((challenge, exclude, name))
        })
        .await?;
    let id = uuid::Uuid::parse_str(&user.uid).map_err(AppError::internal)?;
    Ok(Json(PasskeyCreateOptions {
        challenge: B64(challenge),
        rp_name: format!("OpnTerm ({})", site.rp_id),
        rp_id: site.rp_id,
        user_id: B64(passkey_user_handle(&id)),
        user_name: name.unwrap_or_else(|| user.email.clone()),
        user_display_name: format!("{} (sign-in)", user.email),
        exclude: exclude.into_iter().map(B64).collect(),
        timeout_ms: TIMEOUT_MS,
    }))
}

/// The WebAuthn user id of the account's sign-in passkeys. Not the
/// account's id: the browser's unlock passkeys (W7) use that, and many
/// passkey managers replace a passkey of the same site and user id, which
/// would delete the unlock passkey. The server finds passkeys by their
/// credential id, never by this.
fn passkey_user_handle(id: &uuid::Uuid) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"OpnTerm sign-in passkey\0");
    h.update(id.as_bytes());
    h.finalize()[..16].to_vec()
}

/// The name a passkey is listed under.
fn passkey_name(s: &str) -> Result<String, AppError> {
    let name: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(PASSKEY_NAME_MAX)
        .collect();
    let name = name.trim().to_string();
    Ok(if name.is_empty() {
        "Passkey".into()
    } else {
        name
    })
}

/// `POST /v1/account/passkeys`: a new sign-in passkey, after the master
/// password.
pub async fn add(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<PasskeyAddRequest>,
) -> Result<Json<PasskeysResponse>, AppError> {
    let site = site(&state)?;
    let name = passkey_name(&req.name)?;
    reauth(&state, ip, &user.uid, &user.email, &req.current_auth_key).await?;
    let challenge =
        webauthn::client_data_challenge(&req.client_data_json.0, "webauthn.create", &site)
            .map_err(refused)?;
    let auth_data = webauthn::attestation_auth_data(&req.attestation_object.0).map_err(refused)?;
    let data = webauthn::auth_data(&auth_data, &site).map_err(refused)?;
    let (credential, cose) = data
        .attested
        .ok_or(AppError::bad_request("the passkey's answer is not valid"))?;
    webauthn::public_key(&cose).map_err(|r| match r {
        Refused::Check(_) => AppError::bad_request(
            "this passkey uses a kind of key OpnTerm does not check; try another passkey manager",
        ),
        other => refused(other),
    })?;
    let uid = user.uid.clone();
    let passkeys = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !take_challenge(&tx, &challenge, KIND_ADD, Some(&uid), now)? {
                return Err(AppError::bad_request(
                    "the passkey took too long; add it again",
                ));
            }
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM passkeys WHERE user_id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            if count >= MAX_PASSKEYS {
                tx.commit()?;
                return Err(AppError::bad_request(
                    "this account has as many passkeys as it can; remove one first",
                ));
            }
            let taken: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM passkeys WHERE credential_id = ?1)",
                [&credential],
                |r| r.get(0),
            )?;
            if taken {
                tx.commit()?;
                return Err(AppError::bad_request("this passkey is already added"));
            }
            tx.execute(
                "INSERT INTO passkeys (id, user_id, credential_id, public_key, sign_count, name,
                    created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    uid,
                    credential,
                    cose,
                    data.sign_count,
                    name,
                    now
                ],
            )?;
            let out = list(&tx, &uid)?;
            tx.commit()?;
            Ok(out)
        })
        .await?;
    tracing::info!("a sign-in passkey was added");
    crate::notify::event(
        &state,
        &user.uid,
        opnterm_proto::notify::Kind::Device,
        "A sign-in passkey was added to your OpnTerm account".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(PasskeysResponse { passkeys }))
}

/// `DELETE /v1/account/passkeys/{id}`.
pub async fn remove(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<PasskeysResponse>, AppError> {
    let who = user.uid.clone();
    let passkeys = state
        .db
        .call(move |c| {
            let n = c.execute(
                "DELETE FROM passkeys WHERE id = ?1 AND user_id = ?2",
                params![id, user.uid],
            )?;
            if n == 0 {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            list(c, &user.uid)
        })
        .await?;
    crate::notify::event(
        &state,
        &who,
        opnterm_proto::notify::Kind::Device,
        "A sign-in passkey was removed from your OpnTerm account".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(PasskeysResponse { passkeys }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_handle_is_not_the_account_id() {
        let id = uuid::Uuid::new_v4();
        let h = passkey_user_handle(&id);
        assert_eq!(h.len(), 16);
        assert_ne!(h, id.as_bytes().to_vec());
        assert_eq!(h, passkey_user_handle(&id));
    }

    #[test]
    fn names() {
        assert_eq!(passkey_name("  Bitwarden ").unwrap(), "Bitwarden");
        assert_eq!(passkey_name("\u{7}").unwrap(), "Passkey");
        assert_eq!(
            passkey_name(&"x".repeat(200)).unwrap().chars().count(),
            PASSKEY_NAME_MAX
        );
    }
}
