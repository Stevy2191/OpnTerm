// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin account recovery (off unless an admin turns it on). The server only
//! stores and hands out what the clients sealed: the recovery public key,
//! each admin's identity and their copy of the private key (sealed to the
//! identity), each account's escrow (its account key sealed to the public
//! key), and for an approved request the account key sealed by a one-time
//! code. It never holds a private key or an account key in the clear.
//!
//! - `GET /v1/admin/recovery` (admins): the state, the requests and what this
//!   admin's device needs.
//! - `PUT /v1/admin/recovery/identity`, `POST .../enable`, `.../disable`,
//!   `.../grant`, `.../requests/{id}/approve`, `.../deny` (admins).
//! - `GET`/`PUT /v1/account/admin-recovery` (signed in): the public key to
//!   seal to, and the escrow, with the account's recovery proof.
//! - `POST /v1/recovery/request` (before sign-in): asks the admins.
//!
//! Each step is logged with account ids, never addresses.

use super::auth::{auth_key, recovery_hash};
use super::{AdminUser, ApiJson, AuthUser, ClientIp, State, settle};
use crate::limit::{self, Key};
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::{
    AccountAdminRecovery, AdminEscrowRequest, AdminIdentityKeys, AdminRecoveryApprove,
    AdminRecoveryDisable, AdminRecoveryEnable, AdminRecoveryGrant, AdminRecoveryStatus,
    AdminWithoutKey, B64, Empty, ErrorCode, RecoveryRequestRow, RecoveryStartRequest,
    normalize_email,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use subtle::ConstantTimeEq;

/// A public key, an ephemeral key + sealed 32 bytes, a sealed 32 bytes.
const PUBLIC_LEN: usize = 32;
const BOXED_LEN: usize = 32 + 24 + 32 + 16;
const SEALED_LEN: usize = crate::crypto::SEALED_LEN;
/// How long a code an admin made stays usable.
const HANDOFF_TTL: i64 = 24 * 60 * 60;

fn check_len(b: &B64, len: usize, what: &'static str) -> Result<(), AppError> {
    if b.len() != len {
        return Err(AppError::bad_request(what));
    }
    Ok(())
}

/// The server's recovery public key, while admin recovery is on.
pub(crate) fn public_key(c: &Connection) -> rusqlite::Result<Option<Vec<u8>>> {
    c.query_row(
        "SELECT public_key FROM admin_recovery WHERE id = 1",
        [],
        |r| r.get(0),
    )
    .optional()
}

/// Checks the signed-in admin's current auth key (a wrong one counts toward
/// the lockout, as a wrong password does).
async fn check_password(
    state: &State,
    ip: std::net::IpAddr,
    user: &AuthUser,
    key: &B64,
) -> Result<(), AppError> {
    let current = auth_key(key)?;
    let uid = user.uid.clone();
    let keys = [Key::Ip(ip), Key::Account(user.email.clone())];
    let (hash, reserved) = state
        .db
        .call(move |c| {
            let reserved = limit::reserve(c, &keys, now())?;
            let h: String =
                c.query_row("SELECT auth_hash FROM users WHERE id = ?1", [&uid], |r| {
                    r.get(0)
                })?;
            Ok((h, reserved))
        })
        .await?;
    let verdict = state.hasher.verify(current, Some(hash)).await;
    if !settle(state, &reserved, verdict).await? {
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    let held = reserved.clone();
    let r = state.db.call(move |c| limit::release(c, &reserved)).await;
    settle(state, &held, r).await
}

fn uuid(s: &str) -> Result<uuid::Uuid, AppError> {
    uuid::Uuid::parse_str(s).map_err(|_| AppError::Internal("bad id in the database".into()))
}

pub async fn status(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
) -> Result<Json<AdminRecoveryStatus>, AppError> {
    let uid = admin.uid;
    let out = state
        .db
        .call(move |c| {
            let t = now();
            let public = public_key(c)?;
            let identity = c
                .query_row(
                    "SELECT public_key, sealed FROM admin_identities WHERE user_id = ?1",
                    [&uid],
                    |r| {
                        Ok(AdminIdentityKeys {
                            public_key: B64(r.get(0)?),
                            sealed: B64(r.get(1)?),
                        })
                    },
                )
                .optional()?;
            let grant: Option<Vec<u8>> = c
                .query_row(
                    "SELECT grant_box FROM admin_recovery_grants WHERE user_id = ?1",
                    [&uid],
                    |r| r.get(0),
                )
                .optional()?;
            let mut without_key = Vec::new();
            let mut stmt = c.prepare(
                "SELECT u.id, u.email, i.public_key FROM users u
                 JOIN admin_identities i ON i.user_id = u.id
                 LEFT JOIN admin_recovery_grants g ON g.user_id = u.id
                 WHERE u.is_admin = 1 AND u.disabled = 0 AND g.user_id IS NULL
                 ORDER BY u.email",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?;
            for row in rows {
                let (id, email, key) = row?;
                without_key.push(AdminWithoutKey {
                    user_id: uuid(&id)?,
                    email,
                    public_key: B64(key),
                });
            }
            let (enrolled, accounts): (u32, u32) = c.query_row(
                "SELECT COUNT(admin_escrow), COUNT(*) FROM users WHERE disabled = 0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mut requests = Vec::new();
            let mut stmt = c.prepare(
                "SELECT q.id, q.user_id, u.email, q.created_at, q.state, q.expires_at,
                        u.admin_escrow
                 FROM recovery_requests q JOIN users u ON u.id = q.user_id
                 ORDER BY q.created_at DESC LIMIT 50",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<Vec<u8>>>(6)?,
                ))
            })?;
            for row in rows {
                let (id, user, email, created_at, mut st, expires_at, escrow) = row?;
                if st == "approved" && expires_at.is_some_and(|e| e <= t) {
                    st = "expired".into();
                }
                requests.push(RecoveryRequestRow {
                    id: uuid(&id)?,
                    user_id: uuid(&user)?,
                    email,
                    created_at,
                    escrow: (st == "pending").then_some(escrow).flatten().map(B64),
                    expires_at: (st == "approved").then_some(expires_at).flatten(),
                    state: st,
                });
            }
            Ok(AdminRecoveryStatus {
                on: public.is_some(),
                public_key: public.map(B64),
                identity,
                grant: grant.map(B64),
                without_key,
                enrolled,
                accounts,
                requests,
            })
        })
        .await?;
    Ok(Json(out))
}

/// Stores this admin's identity. Not replaced once it holds the key (the
/// copy is sealed to it).
pub async fn identity(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<AdminIdentityKeys>,
) -> Result<Json<Empty>, AppError> {
    check_len(&req.public_key, PUBLIC_LEN, "public_key must be 32 bytes")?;
    check_len(&req.sealed, SEALED_LEN, "sealed has the wrong length")?;
    let uid = admin.uid;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let holds: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM admin_recovery_grants WHERE user_id = ?1)",
                [&uid],
                |r| r.get(0),
            )?;
            if holds {
                return Err(AppError::bad_request(
                    "this admin holds the recovery key: the identity stays",
                ));
            }
            // Approval requests (#110) sealed to the identity it replaces.
            if crate::approvals::sealed_to_other(&tx, &uid, &req.public_key.0)? {
                return Err(AppError::bad_request(
                    "requests sealed to this identity are waiting: the identity stays",
                ));
            }
            tx.execute(
                "INSERT INTO admin_identities (user_id, public_key, sealed, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(user_id) DO UPDATE SET public_key = ?2, sealed = ?3, created_at = ?4",
                params![uid, req.public_key.0, req.sealed.0, now()],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

pub async fn enable(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<AdminRecoveryEnable>,
) -> Result<Json<Empty>, AppError> {
    check_len(&req.public_key, PUBLIC_LEN, "public_key must be 32 bytes")?;
    check_len(&req.grant, BOXED_LEN, "grant has the wrong length")?;
    check_password(&state, ip, &admin, &req.current_auth_key).await?;
    let uid = admin.uid.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if public_key(&tx)?.is_some() {
                return Err(AppError::bad_request("admin recovery is already on"));
            }
            let has_identity: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM admin_identities WHERE user_id = ?1)",
                [&uid],
                |r| r.get(0),
            )?;
            if !has_identity {
                return Err(AppError::bad_request("set up this admin's identity first"));
            }
            let t = now();
            tx.execute(
                "INSERT INTO admin_recovery (id, public_key, created_at, created_by)
                 VALUES (1, ?1, ?2, ?3)",
                params![req.public_key.0, t, uid],
            )?;
            tx.execute(
                "INSERT INTO admin_recovery_grants (user_id, grant_box, granted_by, created_at)
                 VALUES (?1, ?2, ?1, ?3)",
                params![uid, req.grant.0, t],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!(admin = %admin.uid, "admin recovery turned on");
    Ok(Json(Empty {}))
}

/// Turns it off: the key, every copy of it, every escrow and every request
/// are deleted. Turning it on again makes a new key, and accounts enroll
/// again (after being told again).
pub async fn disable(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<AdminRecoveryDisable>,
) -> Result<Json<Empty>, AppError> {
    check_password(&state, ip, &admin, &req.current_auth_key).await?;
    state
        .db
        .call(|c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(
                "DELETE FROM admin_recovery;
                 DELETE FROM admin_recovery_grants;
                 DELETE FROM recovery_requests;
                 UPDATE users SET admin_escrow = NULL;",
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!(admin = %admin.uid, "admin recovery turned off; escrows deleted");
    Ok(Json(Empty {}))
}

/// An admin holding the key gives a copy to another admin (sealed to that
/// admin's identity on the giver's device).
pub async fn grant(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<AdminRecoveryGrant>,
) -> Result<Json<Empty>, AppError> {
    check_len(&req.grant, BOXED_LEN, "grant has the wrong length")?;
    let giver = admin.uid.clone();
    let to = req.user_id.to_string();
    let to_log = to.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if public_key(&tx)?.is_none() {
                return Err(AppError::bad_request("admin recovery is off"));
            }
            let holds: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM admin_recovery_grants WHERE user_id = ?1)",
                [&giver],
                |r| r.get(0),
            )?;
            if !holds {
                return Err(AppError::code(ErrorCode::Forbidden));
            }
            let eligible: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM users u JOIN admin_identities i ON i.user_id = u.id
                 WHERE u.id = ?1 AND u.is_admin = 1 AND u.disabled = 0)",
                [&to],
                |r| r.get(0),
            )?;
            if !eligible {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            tx.execute(
                "INSERT INTO admin_recovery_grants (user_id, grant_box, granted_by, created_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(user_id) DO NOTHING",
                params![to, req.grant.0, giver, now()],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!(admin = %admin.uid, to = %to_log, "admin recovery key given to another admin");
    Ok(Json(Empty {}))
}

fn request_id(id: &str) -> Result<String, AppError> {
    Ok(uuid::Uuid::parse_str(id)
        .map_err(|_| AppError::code(ErrorCode::NotFound))?
        .to_string())
}

/// Approves a pending request: stores the account key sealed by the code
/// the admin's device made (and showed the admin, to hand over in person).
/// The proof must be the account's own, so an escrow that is not the
/// account's key is refused.
pub async fn approve(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<AdminRecoveryApprove>,
) -> Result<Json<Empty>, AppError> {
    check_len(&req.handoff, SEALED_LEN, "handoff has the wrong length")?;
    check_len(&req.recovery_auth, 32, "recovery_auth must be 32 bytes")?;
    let id = request_id(&id)?;
    let proof = recovery_hash(&req.recovery_auth);
    let by = admin.uid.clone();
    let user = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (user, st, hash): (String, String, Option<Vec<u8>>) = tx
                .query_row(
                    "SELECT q.user_id, q.state, u.recovery_hash
                     FROM recovery_requests q JOIN users u ON u.id = q.user_id WHERE q.id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            if st != "pending" {
                return Err(AppError::bad_request("this request is not pending"));
            }
            if !hash.is_some_and(|h| bool::from(h.ct_eq(&proof))) {
                return Err(AppError::bad_request(
                    "the escrow does not hold this account's key",
                ));
            }
            let t = now();
            tx.execute(
                "UPDATE recovery_requests SET state = 'approved', decided_by = ?2,
                     decided_at = ?3, handoff = ?4, expires_at = ?5
                 WHERE id = ?1",
                params![id, by, t, req.handoff.0, t + HANDOFF_TTL],
            )?;
            tx.commit()?;
            Ok(user)
        })
        .await?;
    tracing::info!(admin = %admin.uid, user = %user, "account recovery approved; a one-time code was made");
    Ok(Json(Empty {}))
}

pub async fn deny(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = request_id(&id)?;
    let by = admin.uid.clone();
    let user = state
        .db
        .call(move |c| {
            let user: String = c
                .query_row(
                    "SELECT user_id FROM recovery_requests WHERE id = ?1 AND state IN ('pending', 'approved')",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            c.execute(
                "UPDATE recovery_requests SET state = 'denied', decided_by = ?2, decided_at = ?3,
                     handoff = NULL, expires_at = NULL
                 WHERE id = ?1",
                params![id, by, now()],
            )?;
            Ok(user)
        })
        .await?;
    tracing::info!(admin = %admin.uid, user = %user, "account recovery request denied");
    Ok(Json(Empty {}))
}

pub async fn account_status(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<AccountAdminRecovery>, AppError> {
    let uid = user.uid;
    let out = state
        .db
        .call(move |c| {
            let public = public_key(c)?;
            let enrolled: bool = c.query_row(
                "SELECT admin_escrow IS NOT NULL FROM users WHERE id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            Ok(AccountAdminRecovery {
                on: public.is_some(),
                public_key: public.map(B64),
                enrolled,
            })
        })
        .await?;
    Ok(Json(out))
}

/// Stores the account's escrow. Its recovery proof must match (so only a
/// device that has the account key can, not a stolen access token), and it
/// must be sealed to the current public key.
pub async fn enroll(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<AdminEscrowRequest>,
) -> Result<Json<Empty>, AppError> {
    check_len(&req.public_key, PUBLIC_LEN, "public_key must be 32 bytes")?;
    check_len(&req.escrow, BOXED_LEN, "escrow has the wrong length")?;
    check_len(&req.recovery_auth, 32, "recovery_auth must be 32 bytes")?;
    let proof = recovery_hash(&req.recovery_auth);
    let uid = user.uid.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            match public_key(&tx)? {
                Some(k) if k == req.public_key.0 => {}
                Some(_) => {
                    return Err(AppError::bad_request(
                        "the server's recovery key changed: look again",
                    ));
                }
                None => return Err(AppError::bad_request("admin recovery is off")),
            }
            let hash: Option<Vec<u8>> = tx.query_row(
                "SELECT recovery_hash FROM users WHERE id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            if !hash.is_some_and(|h| bool::from(h.ct_eq(&proof))) {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            tx.execute(
                "UPDATE users SET admin_escrow = ?2 WHERE id = ?1",
                params![uid, req.escrow.0],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!(user = %user.uid, "account enrolled in admin recovery");
    Ok(Json(Empty {}))
}

/// Asks the admins to restore an account. The answer is the same whether
/// or not the address has an account, admin recovery is on or the account
/// is enrolled; only then is a request recorded (one open per account).
pub async fn request(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<RecoveryStartRequest>,
) -> Result<Json<Empty>, AppError> {
    let email = normalize_email(&req.email).ok_or(AppError::bad_request("invalid email"))?;
    let made = state
        .db
        .call(move |c| {
            limit::reserve(c, &[Key::Prelogin(ip)], now())?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if public_key(&tx)?.is_none() {
                return Ok(None);
            }
            let Some(uid) = tx
                .query_row(
                    "SELECT id FROM users
                     WHERE email = ?1 AND disabled = 0 AND admin_escrow IS NOT NULL",
                    [&email],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            else {
                return Ok(None);
            };
            let t = now();
            let open: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM recovery_requests WHERE user_id = ?1
                 AND (state = 'pending' OR (state = 'approved' AND expires_at > ?2)))",
                params![uid, t],
                |r| r.get(0),
            )?;
            if open {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO recovery_requests (id, user_id, created_at, state)
                 VALUES (?1, ?2, ?3, 'pending')",
                params![uuid::Uuid::new_v4().to_string(), uid, t],
            )?;
            tx.commit()?;
            Ok(Some(uid))
        })
        .await?;
    if let Some(uid) = made {
        tracing::info!(user = %uid, "account recovery requested");
    }
    Ok(Json(Empty {}))
}

/// The account key an admin sealed by a one-time code, while it is usable.
pub(crate) fn handoff(c: &Connection, email: &str) -> rusqlite::Result<Option<Vec<u8>>> {
    c.query_row(
        "SELECT q.handoff FROM recovery_requests q JOIN users u ON u.id = q.user_id
         WHERE u.email = ?1 AND u.disabled = 0 AND q.state = 'approved' AND q.expires_at > ?2",
        params![email, now()],
        |r| r.get(0),
    )
    .optional()
    .map(Option::flatten)
}

/// After a reset: a code that was out is used up.
pub(crate) fn used(c: &Connection, uid: &str) -> rusqlite::Result<usize> {
    c.execute(
        "UPDATE recovery_requests SET state = 'used', handoff = NULL
         WHERE user_id = ?1 AND state = 'approved'",
        [uid],
    )
}
