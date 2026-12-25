// SPDX-License-Identifier: AGPL-3.0-or-later
//! Approvals (#110): rules that hold actions until a person says yes.
//!
//! - `GET`/`PUT /v1/identity`: the caller's identity key pair (X25519, the
//!   private half sealed by the account key on the device). Kept in
//!   `admin_identities`, which every account may now use.
//! - `/v1/approvals/rules`: the server's rules (admins change them) and each
//!   person's own. Kept in plain text; every change goes to the approvals
//!   log (`GET /v1/admin/approvals/log`, admins).
//! - `/v1/approvals/requests`: an action a rule held. Its details are sealed
//!   on the asking device: the server keeps them and the sealed keys, and
//!   sees who asked, from which sign-in, the rule, the kind, the times, the
//!   votes and how it ended.
//! - `PUT /v1/approvals/held/{host}`: the rules the apps matched for a host,
//!   so the server can hold what it runs itself on it ([`holding`]): a
//!   scheduled run ([`schedule_gate`]), a host's tunnels and a server
//!   session ([`consume`]).
//!
//! The apps hold what a device runs; that guards against mistakes, not
//! against someone with another SSH client.

use axum::Json;
use axum::extract::{Path, Query, State as S};
use opnterm_proto::approvals::{
    ActionKind, DoneRequest, HeldBy, Identity, IdentityState, KEEP_DAYS, KeyBox, Log, LogEntry,
    MAX_PEOPLE, MAX_REASON, MAX_RULES, MAX_SEALED, MAX_WAITING, NewRequest, PAGE_MAX, People,
    Person, Request, RequestList, RequestQuery, Rule, RuleList, RuleOrder, Scope, ServerDetails,
    State as RState, Vote, VoteRequest, check_rule,
};
use opnterm_proto::notify::{Kind, link};
use opnterm_proto::{B64, Empty, ErrorCode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::collections::HashSet;
use uuid::Uuid;

use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::notify::{self, About, now_ms};
use crate::sessions::whose::Whose;

/// An identity's public key, and its private key sealed by the account key.
const PUBLIC_LEN: usize = 32;
const SEALED_IDENTITY_LEN: usize = crate::crypto::SEALED_LEN;
/// A request key sealed to a public key: ephemeral key, nonce, key, tag.
pub(crate) const BOXED_LEN: usize = 32 + 24 + 32 + 16;
/// The request key sealed with the account key: nonce, key, tag.
const OWN_LEN: usize = 24 + 32 + 16;
/// Rows of the approvals log kept.
const LOG_KEPT: i64 = 1000;
/// Rows of the approvals log one read returns.
const LOG_PAGE: i64 = 200;
/// How often waiting requests are checked for expiry.
const EXPIRE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

// ----- Sealing (what the server seals itself: a held scheduled run) -----

/// How a request's details are sealed. The apps seal and open the same way.
///
/// - A random 32-byte request key K.
/// - `sealed` = nonce (24) || XChaCha20-Poly1305(K, nonce, details,
///   aad = [`DETAILS_AAD`] || request id (16 bytes)).
/// - Each box = ephemeral X25519 public key (32) || nonce (24) ||
///   XChaCha20-Poly1305(B, nonce, K, aad = [`KEY_AAD`] || request id), where
///   B = HKDF-SHA256(ikm = X25519(ephemeral, recipient), salt = ephemeral
///   public || recipient public, info = [`BOX_INFO`]), 32 bytes. A shared
///   secret that is not contributory (a low-order key) is refused.
/// - `own` = nonce || XChaCha20-Poly1305(account key, nonce, K, aad =
///   `"opnterm approval own v1"` || request id) (made and opened by the
///   apps only; the server checks its length).
pub(crate) mod seal {
    use chacha20poly1305::aead::{Aead, Payload};
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    use hkdf::Hkdf;
    use sha2::Sha256;
    use uuid::Uuid;
    use x25519_dalek::{PublicKey, StaticSecret};
    use zeroize::Zeroizing;

    use crate::crypto::random_bytes;

    pub const DETAILS_AAD: &[u8] = b"opnterm approval v1";
    pub const KEY_AAD: &[u8] = b"opnterm approval key v1";
    pub const BOX_INFO: &[u8] = b"opnterm approval box v1";

    pub fn aad(label: &[u8], id: Uuid) -> Vec<u8> {
        let mut a = label.to_vec();
        a.extend_from_slice(id.as_bytes());
        a
    }

    pub fn aead_seal(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Vec<u8> {
        let nonce_bytes = random_bytes::<24>();
        let nonce = XNonce::try_from(&nonce_bytes[..]).expect("24-byte nonce");
        let ct = XChaCha20Poly1305::new(key.into())
            .encrypt(&nonce, Payload { msg, aad })
            .expect("XChaCha20Poly1305 encryption cannot fail for in-memory input");
        let mut out = Vec::with_capacity(24 + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        out
    }

    #[cfg(test)]
    pub fn aead_open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < 24 + 16 {
            return None;
        }
        let (nonce, ct) = sealed.split_at(24);
        let nonce = XNonce::try_from(nonce).ok()?;
        XChaCha20Poly1305::new(key.into())
            .decrypt(&nonce, Payload { msg: ct, aad })
            .ok()
    }

    fn box_key(shared: &[u8; 32], eph: &[u8; 32], to: &[u8; 32]) -> Zeroizing<[u8; 32]> {
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(eph);
        salt[32..].copy_from_slice(to);
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(&salt), shared)
            .expand(BOX_INFO, out.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        out
    }

    /// Seals the request key `k` to the public key `to`; `None` for a
    /// low-order key.
    pub fn seal_key(to: &[u8; 32], id: Uuid, k: &[u8; 32]) -> Option<Vec<u8>> {
        let eph = StaticSecret::from(*Zeroizing::new(random_bytes::<32>()));
        let eph_pub = PublicKey::from(&eph).to_bytes();
        let shared = eph.diffie_hellman(&PublicKey::from(*to));
        if !shared.was_contributory() {
            return None;
        }
        let bk = box_key(shared.as_bytes(), &eph_pub, to);
        let mut out = eph_pub.to_vec();
        out.extend_from_slice(&aead_seal(&bk, &aad(KEY_AAD, id), k));
        Some(out)
    }

    /// Opens what [`seal_key`] sealed to `secret`'s public key (tests).
    #[cfg(test)]
    pub fn open_key(secret: &[u8; 32], id: Uuid, boxed: &[u8]) -> Option<[u8; 32]> {
        if boxed.len() < 32 {
            return None;
        }
        let s = StaticSecret::from(*secret);
        let me = PublicKey::from(&s).to_bytes();
        let (eph, rest) = boxed.split_at(32);
        let eph: [u8; 32] = eph.try_into().ok()?;
        let shared = s.diffie_hellman(&PublicKey::from(eph));
        if !shared.was_contributory() {
            return None;
        }
        let bk = box_key(shared.as_bytes(), &eph, &me);
        aead_open(&bk, &aad(KEY_AAD, id), rest)?.try_into().ok()
    }

    /// Seals `details` for request `id` to each public key: the sealed
    /// details, and one box per key (`None` where the key is unusable).
    pub fn seal_for(id: Uuid, details: &[u8], to: &[[u8; 32]]) -> (Vec<u8>, Vec<Option<Vec<u8>>>) {
        let k = Zeroizing::new(random_bytes::<32>());
        let sealed = aead_seal(&k, &aad(DETAILS_AAD, id), details);
        let boxes = to.iter().map(|p| seal_key(p, id, &k)).collect();
        (sealed, boxes)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sealed_details_open_with_each_box() {
            let a = random_bytes::<32>();
            let b = random_bytes::<32>();
            let pa = PublicKey::from(&StaticSecret::from(a)).to_bytes();
            let pb = PublicKey::from(&StaticSecret::from(b)).to_bytes();
            let id = Uuid::new_v4();
            let (sealed, boxes) = seal_for(id, b"df -h", &[pa, pb, [0u8; 32]]);
            assert!(boxes[2].is_none(), "a low-order key is refused");
            for (s, bx) in [(a, &boxes[0]), (b, &boxes[1])] {
                let k = open_key(&s, id, bx.as_ref().unwrap()).unwrap();
                let d = aead_open(&k, &aad(DETAILS_AAD, id), &sealed).unwrap();
                assert_eq!(d, b"df -h");
            }
            let k = open_key(&a, id, boxes[0].as_ref().unwrap()).unwrap();
            assert!(aead_open(&k, &aad(DETAILS_AAD, Uuid::new_v4()), &sealed).is_none());
            assert!(open_key(&b, id, boxes[0].as_ref().unwrap()).is_none());
        }
    }
}

// ----- Helpers -----

fn kind_str(k: ActionKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "other".into())
}

fn kind_of(s: &str) -> ActionKind {
    serde_json::from_value(serde_json::Value::String(s.into())).unwrap_or(ActionKind::Other)
}

fn state_str(s: RState) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "other".into())
}

fn state_of(s: &str) -> RState {
    serde_json::from_value(serde_json::Value::String(s.into())).unwrap_or(RState::Other)
}

fn uuid(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::internal("bad id in the database"))
}

fn parse_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

fn clean(t: &str, max: usize) -> String {
    t.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A rule as kept: the row's owner and order win over the body's.
fn read_rule(owner: Option<String>, ord: i64, body: &str) -> Result<Rule, AppError> {
    let mut r: Rule = serde_json::from_str(body).map_err(AppError::internal)?;
    r.owner = owner.as_deref().map(uuid).transpose()?;
    r.order = ord;
    Ok(r)
}

fn one_rule(c: &Connection, id: Uuid) -> Result<Option<Rule>, AppError> {
    let row: Option<(Option<String>, i64, String)> = c
        .query_row(
            "SELECT owner, ord, body FROM approval_rules WHERE id = ?1",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(o, ord, b)| read_rule(o, ord, &b)).transpose()
}

/// The server's rules, then `uid`'s own, each in order.
fn rules_for(c: &Connection, uid: &str) -> Result<Vec<Rule>, AppError> {
    let mut st = c.prepare(
        "SELECT owner, ord, body FROM approval_rules WHERE owner IS NULL OR owner = ?1
         ORDER BY owner IS NOT NULL, ord, id",
    )?;
    let rows: Vec<(Option<String>, i64, String)> = st
        .query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(o, ord, b)| read_rule(o, ord, &b))
        .collect()
}

/// The rule applies to `uid`'s actions.
fn applies(rule: &Rule, uid: &str) -> bool {
    match rule.owner {
        Some(o) => o.to_string() == uid,
        None => rule.applies_to.is_empty() || rule.applies_to.iter().any(|p| p.to_string() == uid),
    }
}

/// The rule holds this kind of action. A risky-only rule holds only the
/// risky Docker and Service actions; the other kinds have no safe ones.
fn holds_kind(rule: &Rule, kind: ActionKind, risky: bool) -> bool {
    rule.kinds.contains(&kind)
        && (!rule.risky_only || risky || !matches!(kind, ActionKind::Docker | ActionKind::Service))
}

/// Who may approve the rule's requests now: its people (enabled) and, when
/// it says so, every enabled admin. Sorted, no repeats.
fn approver_ids(c: &Connection, rule: &Rule) -> Result<Vec<String>, AppError> {
    let mut out: Vec<String> = Vec::new();
    for p in &rule.approvers.people {
        let ok: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1 AND disabled = 0)",
            [p.to_string()],
            |r| r.get(0),
        )?;
        if ok {
            out.push(p.to_string());
        }
    }
    if rule.approvers.admins {
        let mut st = c.prepare("SELECT id FROM users WHERE is_admin = 1 AND disabled = 0")?;
        for id in st.query_map([], |r| r.get::<_, String>(0))? {
            out.push(id?);
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn public_key(c: &Connection, uid: &str) -> Result<Option<Vec<u8>>, AppError> {
    Ok(c.query_row(
        "SELECT public_key FROM admin_identities WHERE user_id = ?1",
        [uid],
        |r| r.get(0),
    )
    .optional()?)
}

fn email_of(c: &Connection, uid: &str) -> Result<String, AppError> {
    Ok(
        c.query_row("SELECT email FROM users WHERE id = ?1", [uid], |r| r.get(0))
            .optional()?
            .unwrap_or_default(),
    )
}

fn person(c: &Connection, uid: &str) -> Result<Option<Person>, AppError> {
    let row: Option<(String, bool)> = c
        .query_row(
            "SELECT email, is_admin FROM users WHERE id = ?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((email, admin)) = row else {
        return Ok(None);
    };
    Ok(Some(Person {
        id: uuid(uid)?,
        email,
        admin,
        public_key: public_key(c, uid)?.map(B64),
    }))
}

fn log_event(
    c: &Connection,
    user: &AuthUser,
    event: &str,
    detail: Option<String>,
) -> Result<(), AppError> {
    c.execute(
        "INSERT INTO approvals_log (at, user_id, email, event, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now_ms(), user.uid, user.email, event, detail],
    )?;
    Ok(())
}

fn rule_detail(r: &Rule) -> String {
    let whose = if r.is_server() { "server" } else { "personal" };
    format!("{} ({whose}, {})", r.name, r.id)
}

// ----- Identity -----

/// `GET /v1/identity`.
pub async fn get_identity(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<IdentityState>, AppError> {
    let uid = user.uid;
    let identity = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT public_key, sealed FROM admin_identities WHERE user_id = ?1",
                [&uid],
                |r| {
                    Ok(Identity {
                        public_key: B64(r.get(0)?),
                        sealed: B64(r.get(1)?),
                    })
                },
            )
            .optional()?)
        })
        .await?;
    Ok(Json(IdentityState { identity }))
}

/// `PUT /v1/identity`: stores the caller's identity. One already there is
/// replaced only when nothing depends on it: not while this admin holds the
/// admin recovery key (its copy is sealed to it), nor while a waiting
/// request is sealed to it.
pub async fn put_identity(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<Identity>,
) -> Result<Json<Empty>, AppError> {
    if req.public_key.len() != PUBLIC_LEN {
        return Err(AppError::bad_request("public_key must be 32 bytes"));
    }
    if req.sealed.len() != SEALED_IDENTITY_LEN {
        return Err(AppError::bad_request("sealed has the wrong length"));
    }
    let uid = user.uid;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let have: Option<(Vec<u8>, Vec<u8>)> = tx
                .query_row(
                    "SELECT public_key, sealed FROM admin_identities WHERE user_id = ?1",
                    [&uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((p, s)) = &have {
                if *p == req.public_key.0 && *s == req.sealed.0 {
                    return Ok(());
                }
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
                let sealed_to_it = sealed_to_other(&tx, &uid, &req.public_key.0)?;
                if sealed_to_it {
                    return Err(AppError::bad_request(
                        "requests sealed to this identity are waiting: the identity stays",
                    ));
                }
            }
            tx.execute(
                "INSERT INTO admin_identities (user_id, public_key, sealed, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(user_id) DO UPDATE SET public_key = ?2, sealed = ?3, created_at = ?4",
                params![uid, req.public_key.0, req.sealed.0, crate::now()],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

// ----- Rules -----

/// `GET /v1/approvals/rules`.
pub async fn list_rules(S(state): S<State>, user: AuthUser) -> Result<Json<RuleList>, AppError> {
    let uid = user.uid.clone();
    let rules = state.db.call(move |c| rules_for(c, &uid)).await?;
    Ok(Json(RuleList {
        rules,
        admin: user.is_admin,
    }))
}

/// May `user` change a rule owned by `owner` (`None`: the server's)?
fn may_change(user: &AuthUser, owner: Option<Uuid>) -> Result<(), AppError> {
    match owner {
        None if user.is_admin => Ok(()),
        None => Err(AppError::code(ErrorCode::Forbidden)),
        Some(o) if o.to_string() == user.uid => Ok(()),
        Some(_) => Err(AppError::code(ErrorCode::NotFound)),
    }
}

/// `PUT /v1/approvals/rules/{id}`: adds or changes a rule. `owner` in the
/// body only says which: `None` a server rule (admins), anything else the
/// caller's own. A rule keeps its owner once made.
pub async fn put_rule(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(mut rule): ApiJson<Rule>,
) -> Result<Json<Rule>, AppError> {
    let id = parse_id(&id)?;
    rule.id = id;
    rule.name = clean(&rule.name, opnterm_proto::approvals::MAX_NAME + 1);
    if let Scope::Tag { tag } = &mut rule.scope {
        *tag = tag.trim().to_string();
    }
    rule.kinds.sort();
    rule.kinds.dedup();
    rule.applies_to.sort();
    rule.applies_to.dedup();
    rule.approvers.people.sort();
    rule.approvers.people.dedup();
    let out = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing = one_rule(&tx, id)?;
            let owner = match &existing {
                Some(e) => e.owner,
                None if rule.owner.is_none() => None,
                None => Some(uuid(&user.uid)?),
            };
            may_change(&user, owner)?;
            rule.owner = owner;
            if owner.is_some() {
                // A personal rule applies to its owner only.
                rule.applies_to.clear();
            }
            check_rule(&rule).map_err(|why| AppError::Told(ErrorCode::BadRequest, why.into()))?;
            if owner.is_none() {
                for p in rule.applies_to.iter().chain(&rule.approvers.people) {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1)",
                        [p.to_string()],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        return Err(AppError::bad_request("a person the rule names does not exist"));
                    }
                }
            }
            let owner_s = owner.map(|o| o.to_string());
            let ord = match &existing {
                Some(e) => e.order,
                None => {
                    let (n, max): (i64, Option<i64>) = tx.query_row(
                        "SELECT COUNT(*), MAX(ord) FROM approval_rules WHERE owner IS ?1",
                        [&owner_s],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    if n as usize >= MAX_RULES {
                        return Err(AppError::bad_request("at most 100 rules"));
                    }
                    max.map_or(0, |m| m + 1)
                }
            };
            rule.order = ord;
            let body = serde_json::to_string(&rule).map_err(AppError::internal)?;
            tx.execute(
                "INSERT INTO approval_rules (id, owner, ord, body, updated) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET body = ?4, updated = ?5",
                params![id.to_string(), owner_s, ord, body, now_ms()],
            )?;
            if existing.as_ref().is_some_and(|e| e.scope != rule.scope) {
                drop_from_held(&tx, id)?;
            }
            let event = if existing.is_some() {
                "rule changed"
            } else {
                "rule added"
            };
            log_event(&tx, &user, event, Some(rule_detail(&rule)))?;
            tx.commit()?;
            Ok(rule)
        })
        .await?;
    Ok(Json(out))
}

/// `DELETE /v1/approvals/rules/{id}`. Requests it already held still end
/// as they would have.
pub async fn delete_rule(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let rule = one_rule(&tx, id)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            may_change(&user, rule.owner)?;
            tx.execute("DELETE FROM approval_rules WHERE id = ?1", [id.to_string()])?;
            drop_from_held(&tx, id)?;
            log_event(&tx, &user, "rule removed", Some(rule_detail(&rule)))?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// `PUT /v1/approvals/rules/order`: every one of the server's rules
/// (admins) or of the caller's own, in the new order.
pub async fn order_rules(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<RuleOrder>,
) -> Result<Json<RuleList>, AppError> {
    let uid = user.uid.clone();
    let admin = user.is_admin;
    let rules = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let all = rules_for(&tx, &uid)?;
            let first = req
                .ids
                .first()
                .and_then(|id| all.iter().find(|r| r.id == *id))
                .ok_or(AppError::bad_request("list the rules to order"))?;
            let owner = first.owner;
            may_change(&user, owner)?;
            let group: HashSet<Uuid> = all
                .iter()
                .filter(|r| r.owner == owner)
                .map(|r| r.id)
                .collect();
            let given: HashSet<Uuid> = req.ids.iter().copied().collect();
            if given != group || given.len() != req.ids.len() {
                return Err(AppError::bad_request(
                    "list every rule of the server or every one of yours, once each",
                ));
            }
            for (i, id) in req.ids.iter().enumerate() {
                tx.execute(
                    "UPDATE approval_rules SET ord = ?2, updated = ?3 WHERE id = ?1",
                    params![id.to_string(), i as i64, now_ms()],
                )?;
            }
            let whose = if owner.is_none() {
                "server"
            } else {
                "personal"
            };
            log_event(&tx, &user, "rules reordered", Some(whose.into()))?;
            tx.commit()?;
            rules_for(c, &uid)
        })
        .await?;
    Ok(Json(RuleList { rules, admin }))
}

/// `GET /v1/approvals/rules/{id}/approvers`: who may approve a rule that
/// applies to the caller, with their public keys (to seal a request to).
pub async fn approvers(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<People>, AppError> {
    let id = parse_id(&id)?;
    let uid = user.uid;
    let people = state
        .db
        .call(move |c| {
            let rule = one_rule(c, id)?
                .filter(|r| applies(r, &uid))
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            let mut out = Vec::new();
            for p in approver_ids(c, &rule)? {
                if let Some(p) = person(c, &p)? {
                    out.push(p);
                }
            }
            Ok(out)
        })
        .await?;
    Ok(Json(People { people }))
}

/// `GET /v1/approvals/people` (admins): every enabled account, to pick who
/// a server rule applies to and who approves it.
pub async fn people(
    S(state): S<State>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<People>, AppError> {
    let people = state
        .db
        .call(|c| {
            let ids: Vec<String> = {
                let mut st = c.prepare("SELECT id FROM users WHERE disabled = 0 ORDER BY email")?;
                st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
            };
            let mut out = Vec::new();
            for id in ids {
                if let Some(p) = person(c, &id)? {
                    out.push(p);
                }
            }
            Ok(out)
        })
        .await?;
    Ok(Json(People { people }))
}

/// `GET /v1/admin/approvals/log` (admins): the newest rule changes.
pub async fn read_log(S(state): S<State>, _admin: AdminUser) -> Result<Json<Log>, AppError> {
    let entries = state
        .db
        .call(|c| {
            let mut st = c.prepare(
                "SELECT at, user_id, email, event, detail FROM approvals_log
                 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows: Vec<(i64, String, String, String, Option<String>)> = st
                .query_map([LOG_PAGE], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<Result<_, _>>()?;
            rows.into_iter()
                .map(|(at, user, email, event, detail)| {
                    Ok(LogEntry {
                        at,
                        user: uuid(&user)?,
                        email,
                        event,
                        detail,
                    })
                })
                .collect()
        })
        .await?;
    Ok(Json(Log { entries }))
}

// ----- Requests -----

/// A request's row, as kept.
struct Row {
    id: String,
    user_id: String,
    session_id: Option<String>,
    device_name: String,
    rule_id: String,
    rule_name: String,
    kind: String,
    risky: bool,
    host: Option<String>,
    sealed: Vec<u8>,
    own: Option<Vec<u8>>,
    asked_at: i64,
    expires_at: i64,
    count: u8,
    other_device: bool,
    state: String,
    updated: i64,
    by_server: bool,
    schedule_id: Option<String>,
}

const ROW_COLS: &str = "id, user_id, session_id, device_name, rule_id, rule_name, kind, risky,
    host, sealed, own, asked_at, expires_at, count, self_ok, other_device, state, updated,
    by_server, schedule_id";

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        user_id: r.get(1)?,
        session_id: r.get(2)?,
        device_name: r.get(3)?,
        rule_id: r.get(4)?,
        rule_name: r.get(5)?,
        kind: r.get(6)?,
        risky: r.get(7)?,
        host: r.get(8)?,
        sealed: r.get(9)?,
        own: r.get(10)?,
        asked_at: r.get(11)?,
        expires_at: r.get(12)?,
        count: r.get(13)?,
        other_device: r.get(15)?,
        state: r.get(16)?,
        updated: r.get(17)?,
        by_server: r.get(18)?,
        schedule_id: r.get(19)?,
    })
}

fn load(c: &Connection, id: &str) -> Result<Option<Row>, AppError> {
    Ok(c.query_row(
        &format!("SELECT {ROW_COLS} FROM approval_requests WHERE id = ?1"),
        [id],
        row_of,
    )
    .optional()?)
}

/// Whether `uid` (signed in as `sid`) may vote on the request now.
fn may_vote(c: &Connection, q: &Row, uid: &str, sid: &str) -> Result<bool, AppError> {
    if q.state != "waiting" {
        return Ok(false);
    }
    if !is_voter(c, &q.id, uid)? {
        return Ok(false);
    }
    let voted: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM approval_votes WHERE request_id = ?1 AND user_id = ?2)",
        params![q.id, uid],
        |r| r.get(0),
    )?;
    if voted {
        return Ok(false);
    }
    if q.user_id == uid {
        return Ok(own_vote_ok(q, sid));
    }
    Ok(true)
}

/// Whether `uid` was made a voter on the request when it was asked (from
/// the rule's approvers then: a box alone only lets them read it).
fn is_voter(c: &Connection, id: &str, uid: &str) -> Result<bool, AppError> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM approval_boxes
         WHERE request_id = ?1 AND user_id = ?2 AND voter = 1)",
        params![id, uid],
        |r| r.get(0),
    )?)
}

/// For the asker who is a voter (an approver, with self-approval on): when
/// another device is needed, from another sign-in than the one that asked;
/// a request the server made has no asking sign-in, so never.
fn own_vote_ok(q: &Row, sid: &str) -> bool {
    if !q.other_device {
        return true;
    }
    !q.by_server && q.session_id.as_deref() != Some(sid)
}

/// A vote as kept: who, their email, from, yes, reason, when.
type VoteRow = (String, Option<String>, String, bool, Option<String>, i64);

/// The request as `uid` (signed in as `sid`) sees it.
fn view(c: &Connection, q: &Row, uid: &str, sid: &str) -> Result<Request, AppError> {
    let boxed: Option<Vec<u8>> = c
        .query_row(
            "SELECT key FROM approval_boxes WHERE request_id = ?1 AND user_id = ?2",
            params![q.id, uid],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let mut votes = Vec::new();
    let mut st = c.prepare(
        "SELECT v.user_id, u.email, v.device_name, v.yes, v.reason, v.at
         FROM approval_votes v LEFT JOIN users u ON u.id = v.user_id
         WHERE v.request_id = ?1 ORDER BY v.at, v.user_id",
    )?;
    let rows: Vec<VoteRow> = st
        .query_map([&q.id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    for (by, email, from, yes, reason, at) in rows {
        votes.push(Vote {
            by: uuid(&by)?,
            email: email.unwrap_or_default(),
            from,
            yes,
            reason,
            at,
        });
    }
    let mine = q.user_id == uid;
    Ok(Request {
        id: uuid(&q.id)?,
        rule: uuid(&q.rule_id)?,
        rule_name: q.rule_name.clone(),
        asked_by: uuid(&q.user_id)?,
        asked_email: email_of(c, &q.user_id)?,
        asked_from: q.device_name.clone(),
        from_here: mine && q.session_id.as_deref() == Some(sid),
        asked_at: q.asked_at,
        expires_at: q.expires_at,
        kind: kind_of(&q.kind),
        risky: q.risky,
        host: q.host.as_deref().map(uuid).transpose()?,
        sealed: B64(q.sealed.clone()),
        own: if mine { q.own.clone().map(B64) } else { None },
        boxed: boxed.map(B64),
        votes,
        count: q.count,
        state: state_of(&q.state),
        updated: q.updated,
        can_vote: may_vote(c, q, uid, sid)?,
        by_server: q.by_server,
    })
}

fn set_state(c: &Connection, id: &str, s: RState) -> Result<(), AppError> {
    c.execute(
        "UPDATE approval_requests SET state = ?2, updated = ?3 WHERE id = ?1",
        params![id, state_str(s), now_ms()],
    )?;
    Ok(())
}

/// Ends waiting requests past their time, with a notice to each asker.
/// Returns how many; call [`notify::wake`] after.
pub(crate) fn expire(c: &Connection) -> Result<usize, AppError> {
    let t = now_ms();
    let gone: Vec<(String, String, String, bool)> = {
        let mut st = c.prepare(
            "UPDATE approval_requests SET state = 'expired', updated = ?1
             WHERE (state = 'waiting' AND expires_at <= ?1)
                OR (state = 'approved' AND use_by IS NOT NULL AND use_by <= ?1)
             RETURNING id, user_id, kind, approved_at IS NOT NULL",
        )?;
        st.query_map([t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?
    };
    for (_, user, kind, approved) in &gone {
        let short = kind_of(kind).short();
        let title = if *approved {
            format!("Your approval expired before it was used: {short}")
        } else {
            format!("Your request expired, nobody approved it: {short}")
        };
        notify::add(
            c,
            user,
            Kind::ApprovalResult,
            &title,
            &About::link(link::APPROVALS),
        )?;
    }
    Ok(gone.len())
}

/// Drops ended requests past [`KEEP_DAYS`] and old log rows.
pub(crate) fn sweep(c: &Connection) -> Result<usize, AppError> {
    let n = c.execute(
        "DELETE FROM approval_requests WHERE state NOT IN ('waiting', 'approved')
         AND updated < ?1",
        [now_ms() - KEEP_DAYS * 24 * 60 * 60 * 1000],
    )?;
    c.execute(
        "DELETE FROM approvals_log WHERE id NOT IN (
             SELECT id FROM approvals_log ORDER BY id DESC LIMIT ?1)",
        [LOG_KEPT],
    )?;
    Ok(n)
}

/// Expires requests every minute, so askers hear in time.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(EXPIRE_EVERY);
        loop {
            tick.tick().await;
            match state.db.call(|c| expire(c)).await {
                Ok(0) => {}
                Ok(_) => notify::wake(&state),
                Err(e) => tracing::warn!("approval expiry failed: {e}"),
            }
        }
    });
}

/// Who of `approvers` can vote on a request `asker` makes under `rule`, and
/// whether the asker can.
fn eligible(rule: &Rule, approvers: &[String], asker: &str) -> (Vec<String>, bool) {
    let others = approvers.iter().filter(|a| *a != asker).cloned().collect();
    let me = rule.self_ok && approvers.iter().any(|a| a == asker);
    (others, me)
}

fn not_enough(have: usize, need: u8) -> AppError {
    AppError::Told(
        ErrorCode::BadRequest,
        format!(
            "Nobody can approve this yet: it needs {need} approval(s), and {have} of the people \
             who may approve have set up approvals on a device (signed in with an app that has \
             them)."
        ),
    )
}

fn device_name(c: &Connection, sid: &str) -> Result<String, AppError> {
    Ok(c.query_row(
        "SELECT device_name FROM sessions WHERE id = ?1",
        [sid],
        |r| r.get(0),
    )
    .optional()?
    .unwrap_or_default())
}

/// `POST /v1/approvals/requests`: an action a rule held.
pub async fn ask(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<NewRequest>,
) -> Result<Json<Request>, AppError> {
    if req.sealed.is_empty() || req.sealed.len() > MAX_SEALED {
        return Err(AppError::bad_request("the details are empty or too large"));
    }
    if req.own.len() != OWN_LEN {
        return Err(AppError::bad_request("own has the wrong length"));
    }
    if req.boxes.len() > MAX_PEOPLE + 1 || req.boxes.iter().any(|b| b.key.len() != BOXED_LEN) {
        return Err(AppError::bad_request("a box has the wrong length"));
    }
    if req.kind == ActionKind::Other {
        return Err(AppError::bad_request("an unknown kind of action"));
    }
    let st = state.clone();
    let out = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            expire(&tx)?;
            let rule = one_rule(&tx, req.rule)?
                .filter(|r| applies(r, &user.uid))
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            if !rule.on || !holds_kind(&rule, req.kind, req.risky) {
                return Err(AppError::bad_request("that rule does not hold this action"));
            }
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM approval_requests WHERE id = ?1)",
                [req.id.to_string()],
                |r| r.get(0),
            )?;
            if exists {
                return Err(AppError::bad_request("a request with this id exists"));
            }
            let waiting: i64 = tx.query_row(
                "SELECT COUNT(*) FROM approval_requests WHERE user_id = ?1 AND state = 'waiting'",
                [&user.uid],
                |r| r.get(0),
            )?;
            if waiting as usize >= MAX_WAITING {
                return Err(AppError::bad_request(
                    "too many requests are waiting: cancel some first",
                ));
            }
            let approvers = approver_ids(&tx, &rule)?;
            let (others, me) = eligible(&rule, &approvers, &user.uid);
            let mut boxes: Vec<(String, Option<Vec<u8>>)> = Vec::new();
            for KeyBox { user: to, key } in &req.boxes {
                let to = to.to_string();
                if to == user.uid {
                    continue;
                }
                if !others.contains(&to) {
                    return Err(AppError::bad_request(
                        "a box is for someone who may not approve",
                    ));
                }
                if public_key(&tx, &to)?.is_none() {
                    return Err(AppError::bad_request(
                        "a box is for someone without an identity",
                    ));
                }
                if !boxes.iter().any(|(u, _)| *u == to) {
                    boxes.push((to, Some(key.0.clone())));
                }
            }
            let mine_box = req
                .boxes
                .iter()
                .find(|b| b.user.to_string() == user.uid)
                .map(|b| b.key.0.clone());
            let have = boxes.len() + usize::from(me);
            if have < usize::from(rule.count) {
                return Err(not_enough(have, rule.count));
            }
            if me {
                boxes.push((user.uid.clone(), mine_box));
            }
            let t = now_ms();
            let id = req.id.to_string();
            tx.execute(
                "INSERT INTO approval_requests (id, user_id, session_id, device_name, rule_id,
                 rule_name, kind, risky, host, sealed, own, asked_at, expires_at, count, self_ok,
                 other_device, state, updated, by_server)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                 'waiting', ?12, 0)",
                params![
                    id,
                    user.uid,
                    user.sid,
                    device_name(&tx, &user.sid)?,
                    rule.id.to_string(),
                    rule.name,
                    kind_str(req.kind),
                    req.risky,
                    req.host.map(|h| h.to_string()),
                    req.sealed.0,
                    req.own.0,
                    t,
                    t + rule.wait_secs * 1000,
                    rule.count,
                    rule.self_ok,
                    rule.other_device,
                ],
            )?;
            // Each row here is an approver the rule names now (and the
            // asker only when an approver with self-approval on): voters.
            for (to, key) in &boxes {
                tx.execute(
                    "INSERT INTO approval_boxes (request_id, user_id, key, voter)
                     VALUES (?1, ?2, ?3, 1)",
                    params![id, to, key],
                )?;
            }
            asked_notices(&tx, &user.uid, &user.email, req.kind, &boxes)?;
            let q = load(&tx, &id)?.ok_or(AppError::internal("the request went away"))?;
            let v = view(&tx, &q, &user.uid, &user.sid)?;
            tx.commit()?;
            Ok(v)
        })
        .await?;
    notify::wake(&st);
    Ok(Json(out))
}

/// Tells each person who may vote that a request waits for them.
fn asked_notices(
    c: &Connection,
    asker: &str,
    email: &str,
    kind: ActionKind,
    voters: &[(String, Option<Vec<u8>>)],
) -> Result<(), AppError> {
    for (to, _) in voters {
        let title = if to == asker {
            format!(
                "Approve your own request from another device: {}",
                kind.short()
            )
        } else {
            format!("{email} asks for approval: {}", kind.short())
        };
        notify::add(
            c,
            to,
            Kind::ApprovalRequest,
            &title,
            &About::link(link::APPROVALS),
        )?;
    }
    Ok(())
}

/// `GET /v1/approvals/requests?after=`.
pub async fn list(
    S(state): S<State>,
    user: AuthUser,
    Query(q): Query<RequestQuery>,
) -> Result<Json<RequestList>, AppError> {
    let after = q.after.unwrap_or(0);
    let st = state.clone();
    let (out, expired) = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let expired = expire(&tx)?;
            let rows: Vec<Row> = {
                let mut s = tx.prepare(&format!(
                    "SELECT {ROW_COLS} FROM approval_requests
                     WHERE (user_id = ?1 OR id IN
                        (SELECT request_id FROM approval_boxes WHERE user_id = ?1))
                     AND updated >= ?2 ORDER BY updated, id LIMIT ?3"
                ))?;
                s.query_map(params![user.uid, after, PAGE_MAX as i64 + 1], row_of)?
                    .collect::<Result<_, _>>()?
            };
            let more = rows.len() > PAGE_MAX;
            let mut requests = Vec::new();
            for r in rows.iter().take(PAGE_MAX) {
                requests.push(view(&tx, r, &user.uid, &user.sid)?);
            }
            let waiting: u32 = tx.query_row(
                "SELECT COUNT(*) FROM approval_requests q
                 JOIN approval_boxes b ON b.request_id = q.id AND b.user_id = ?1
                     AND b.voter = 1
                 WHERE q.state = 'waiting'
                 AND NOT EXISTS (SELECT 1 FROM approval_votes v
                     WHERE v.request_id = q.id AND v.user_id = ?1)
                 AND (q.user_id != ?1 OR q.other_device = 0
                     OR (q.by_server = 0 AND q.session_id IS NOT ?2))",
                params![user.uid, user.sid],
                |r| r.get(0),
            )?;
            tx.commit()?;
            Ok((
                RequestList {
                    requests,
                    waiting,
                    more,
                },
                expired,
            ))
        })
        .await?;
    if expired > 0 {
        notify::wake(&st);
    }
    Ok(Json(out))
}

/// `POST /v1/approvals/requests/{id}/vote`.
pub async fn vote(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<VoteRequest>,
) -> Result<Json<Request>, AppError> {
    let id = parse_id(&id)?.to_string();
    let reason = req
        .reason
        .as_deref()
        .map(|r| clean(r, MAX_REASON))
        .filter(|r| !r.is_empty());
    if req
        .reason
        .as_deref()
        .is_some_and(|r| r.chars().count() > MAX_REASON)
    {
        return Err(AppError::bad_request("a reason of at most 300 characters"));
    }
    let st = state.clone();
    let (out, run) = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            expire(&tx)?;
            let q = load(&tx, &id)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            let listed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM approval_boxes WHERE request_id = ?1 AND user_id = ?2)",
                params![id, user.uid],
                |r| r.get(0),
            )?;
            if !listed && q.user_id != user.uid {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            if q.state != "waiting" {
                return Err(AppError::bad_request("it is no longer waiting"));
            }
            if !may_vote(&tx, &q, &user.uid, &user.sid)? {
                let voter = is_voter(&tx, &id, &user.uid)?;
                let why = match (q.user_id == user.uid, voter) {
                    (true, false) => "you may not approve your own request",
                    (true, true) if !own_vote_ok(&q, &user.sid) => {
                        "approve it from another device than the one that asked"
                    }
                    (false, false) => "you may read this request but not approve it",
                    _ => "you answered it already",
                };
                return Err(AppError::Api(ErrorCode::Forbidden, why));
            }
            tx.execute(
                "INSERT INTO approval_votes (request_id, user_id, session_id, device_name, yes,
                 reason, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    user.uid,
                    user.sid,
                    device_name(&tx, &user.sid)?,
                    req.yes,
                    reason,
                    now_ms()
                ],
            )?;
            let yes: i64 = tx.query_row(
                "SELECT COUNT(*) FROM approval_votes WHERE request_id = ?1 AND yes = 1",
                [&id],
                |r| r.get(0),
            )?;
            let short = kind_of(&q.kind).short();
            let mut run = None;
            if !req.yes {
                set_state(&tx, &id, RState::Denied)?;
                let title = format!("Your request was denied by {}: {short}", user.email);
                notify::add(
                    &tx,
                    &q.user_id,
                    Kind::ApprovalResult,
                    &title,
                    &About::link(link::APPROVALS),
                )?;
            } else if yes >= i64::from(q.count) {
                set_state(&tx, &id, RState::Approved)?;
                // An approval is good for as long as the request could wait.
                let t = now_ms();
                tx.execute(
                    "UPDATE approval_requests SET approved_at = ?2, use_by = ?2 + (expires_at - asked_at)
                     WHERE id = ?1",
                    params![id, t],
                )?;
                let title = if q.by_server {
                    format!("Approved, running now: {short}")
                } else {
                    format!("Your request was approved: {short}")
                };
                notify::add(
                    &tx,
                    &q.user_id,
                    Kind::ApprovalResult,
                    &title,
                    &About::link(link::APPROVALS),
                )?;
                if q.by_server
                    && let (Some(s), Some(h)) = (&q.schedule_id, &q.host)
                {
                    run = Some((uuid(s)?, uuid(h)?));
                }
            } else {
                tx.execute(
                    "UPDATE approval_requests SET updated = ?2 WHERE id = ?1",
                    params![id, now_ms()],
                )?;
            }
            let q = load(&tx, &id)?.ok_or(AppError::internal("the request went away"))?;
            let v = view(&tx, &q, &user.uid, &user.sid)?;
            tx.commit()?;
            Ok((v, run))
        })
        .await?;
    notify::wake(&st);
    if let Some((schedule, host)) = run {
        crate::sessions::schedules::start_now(&st, schedule, host).await;
    }
    Ok(Json(out))
}

/// `POST /v1/approvals/requests/{id}/cancel` (the asker).
pub async fn cancel(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Request>, AppError> {
    change_own(state, user, id, |q| match q.state.as_str() {
        "waiting" | "approved" if !q.by_server || q.state == "waiting" => Ok(RState::Cancelled),
        _ => Err(AppError::bad_request("it can no longer be cancelled")),
    })
    .await
}

/// `POST /v1/approvals/requests/{id}/done` (the asker, once it ran).
pub async fn done(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<DoneRequest>,
) -> Result<Json<Request>, AppError> {
    change_own(state, user, id, move |q| match q.state.as_str() {
        "approved" if !q.by_server => Ok(if req.ok { RState::Done } else { RState::Failed }),
        _ => Err(AppError::bad_request("it is not approved")),
    })
    .await
}

async fn change_own(
    state: State,
    user: AuthUser,
    id: String,
    to: impl FnOnce(&Row) -> Result<RState, AppError> + Send + 'static,
) -> Result<Json<Request>, AppError> {
    let id = parse_id(&id)?.to_string();
    let out = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            expire(&tx)?;
            let q = load(&tx, &id)?
                .filter(|q| q.user_id == user.uid)
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            let s = to(&q)?;
            set_state(&tx, &id, s)?;
            let q = load(&tx, &id)?.ok_or(AppError::internal("the request went away"))?;
            let v = view(&tx, &q, &user.uid, &user.sid)?;
            tx.commit()?;
            Ok(v)
        })
        .await?;
    notify::wake(&state);
    Ok(Json(out))
}

// ----- What the server runs itself -----

/// `PUT /v1/approvals/held/{host}`: the rules the caller's apps matched for
/// a host. Only rules that exist and apply to the caller are kept, and a
/// server rule already recorded for the host is never dropped by this.
///
/// A rule scoped to tags, folders or workspaces holds a host's server
/// actions only once the apps reported it: until that first report it fails
/// open (the apps send it for every host, and again when rules, tags or
/// folders change).
pub async fn put_held(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
    ApiJson(req): ApiJson<HeldBy>,
) -> Result<Json<HeldBy>, AppError> {
    let host = parse_id(&host)?.to_string();
    if req.rules.len() > MAX_RULES * 2 {
        return Err(AppError::bad_request("too many rules"));
    }
    let uid = user.uid;
    let out = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let all = rules_for(&tx, &uid)?;
            let mut rules: Vec<Uuid> = req
                .rules
                .iter()
                .copied()
                .filter(|id| all.iter().any(|r| r.id == *id && applies(r, &uid)))
                .collect();
            // A server rule once matched stays: a person cannot take their
            // host out of an admin's rule. Only an admin changing the rule's
            // hosts (or removing it) clears it.
            for id in held_rules(&tx, &uid, &host)? {
                if all.iter().any(|r| r.id == id && r.is_server()) {
                    rules.push(id);
                }
            }
            rules.sort();
            rules.dedup();
            if rules.is_empty() {
                tx.execute(
                    "DELETE FROM approval_held WHERE user_id = ?1 AND host = ?2",
                    params![uid, host],
                )?;
            } else {
                let json = serde_json::to_string(&rules).map_err(AppError::internal)?;
                tx.execute(
                    "INSERT INTO approval_held (user_id, host, rules) VALUES (?1, ?2, ?3)
                     ON CONFLICT(user_id, host) DO UPDATE SET rules = ?3",
                    params![uid, host, json],
                )?;
            }
            tx.commit()?;
            Ok(HeldBy { rules })
        })
        .await?;
    Ok(Json(out))
}

/// The rules recorded for `uid`'s `host`.
fn held_rules(c: &Connection, uid: &str, host: &str) -> Result<Vec<Uuid>, AppError> {
    Ok(c.query_row(
        "SELECT rules FROM approval_held WHERE user_id = ?1 AND host = ?2",
        params![uid, host],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .and_then(|j| serde_json::from_str(&j).ok())
    .unwrap_or_default())
}

/// Takes rule `id` out of every host's record (its hosts changed, or it was
/// removed): the apps report again which hosts it holds.
fn drop_from_held(c: &Connection, id: Uuid) -> Result<(), AppError> {
    let rows: Vec<(String, String, String)> = {
        let mut st = c.prepare("SELECT user_id, host, rules FROM approval_held")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    for (user, host, json) in rows {
        let mut ids: Vec<Uuid> = serde_json::from_str(&json).unwrap_or_default();
        if !ids.contains(&id) {
            continue;
        }
        ids.retain(|r| *r != id);
        if ids.is_empty() {
            c.execute(
                "DELETE FROM approval_held WHERE user_id = ?1 AND host = ?2",
                params![user, host],
            )?;
        } else {
            let json = serde_json::to_string(&ids).map_err(AppError::internal)?;
            c.execute(
                "UPDATE approval_held SET rules = ?3 WHERE user_id = ?1 AND host = ?2",
                params![user, host, json],
            )?;
        }
    }
    Ok(())
}

/// The first rule (in order) that holds `kind` on `uid`'s `host` when the
/// server does it: on, applies to them, holds the kind, and holds every
/// host or was matched to this one by the apps.
pub(crate) fn holding(
    c: &Connection,
    uid: &str,
    host: Uuid,
    kind: ActionKind,
    risky: bool,
) -> Result<Option<Rule>, AppError> {
    let held = held_rules(c, uid, &host.to_string())?;
    let rules = rules_for(c, uid)?;
    Ok(first_holding(rules, uid, &held, kind, risky))
}

/// [`holding`] for a scheduled run of `whose`, which `asker` made. A shared
/// workspace's own work is held by the server's rules only, those any
/// member's apps matched to the host; a personal rule holds only what its
/// person does.
fn holding_run(
    c: &Connection,
    whose: &Whose,
    asker: &str,
    host: Uuid,
) -> Result<Option<Rule>, AppError> {
    let kind = ActionKind::Schedule;
    let Whose::Shared(ws) = whose else {
        return holding(c, asker, host, kind, false);
    };
    let mut held = Vec::new();
    let mut st = c.prepare("SELECT user_id FROM workspace_members WHERE workspace = ?1")?;
    for uid in st.query_map([&ws.as_bytes()[..]], |r| r.get::<_, String>(0))? {
        held.extend(held_rules(c, &uid?, &host.to_string())?);
    }
    let mut rules = rules_for(c, asker)?;
    rules.retain(Rule::is_server);
    Ok(first_holding(rules, asker, &held, kind, false))
}

fn first_holding(
    rules: Vec<Rule>,
    uid: &str,
    held: &[Uuid],
    kind: ActionKind,
    risky: bool,
) -> Option<Rule> {
    rules.into_iter().find(|r| {
        r.on && applies(r, uid)
            && holds_kind(r, kind, risky)
            && match r.scope {
                Scope::All => true,
                Scope::Other => false,
                _ => held.contains(&r.id),
            }
    })
}

/// For an action the server does on `host` that a rule may hold: `Ok` when
/// no rule holds it, or when `approval` names an approved request of the
/// caller for this kind and host under the holding rule (which is used
/// up: Done). When several rules hold it, the first in order decides (the
/// server's rules come before personal ones).
pub(crate) fn consume(
    c: &Connection,
    uid: &str,
    host: Uuid,
    kind: ActionKind,
    approval: Option<Uuid>,
) -> Result<(), AppError> {
    if let Some(id) = check(c, uid, host, kind, approval)? {
        set_state(c, &id, RState::Done)?;
    }
    Ok(())
}

/// [`consume`] without using the approval up: `Some` names the approved
/// request that lets the action through, `None` when no rule holds it.
pub(crate) fn check(
    c: &Connection,
    uid: &str,
    host: Uuid,
    kind: ActionKind,
    approval: Option<Uuid>,
) -> Result<Option<String>, AppError> {
    expire(c)?;
    let Some(rule) = holding(c, uid, host, kind, false)? else {
        return Ok(None);
    };
    let Some(id) = approval else {
        return Err(AppError::Told(
            ErrorCode::ApprovalNeeded,
            format!(
                "an approval rule holds this ({}): ask for approval",
                rule.id
            ),
        ));
    };
    let q = load(c, &id.to_string())?;
    // The approval must be for the rule that holds the action: the first
    // in order, so a server rule before any personal one. An approval made
    // under another rule (say a personal one the person approves
    // themselves) never gets past it.
    let ok = q.as_ref().is_some_and(|q| {
        q.user_id == uid
            && q.rule_id == rule.id.to_string()
            && q.state == "approved"
            && !q.by_server
            && kind_of(&q.kind) == kind
            && q.host.as_deref() == Some(host.to_string().as_str())
    });
    if !ok {
        return Err(AppError::Told(
            ErrorCode::ApprovalNeeded,
            format!(
                "that approval is not for this rule, or not approved, or used ({}): ask again",
                rule.id
            ),
        ));
    }
    Ok(Some(id.to_string()))
}

/// Ends the waiting and approved requests of schedule `id` (it changed or
/// went away: what was approved is not what would run).
pub(crate) fn cancel_for_schedule(c: &Connection, id: Uuid) -> Result<(), AppError> {
    c.execute(
        "UPDATE approval_requests SET state = 'cancelled', updated = ?2
         WHERE schedule_id = ?1 AND by_server = 1 AND state IN ('waiting', 'approved')",
        params![id.to_string(), now_ms()],
    )?;
    Ok(())
}

/// What a held scheduled run would do, as a hash: the commands and the
/// host. An approval is for exactly that.
fn bound(d: &ServerDetails) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(d.host.as_bytes());
    h.update(d.schedule.as_bytes());
    h.update((d.body.len() as u64).to_be_bytes());
    h.update(d.body.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Replacing `uid`'s identity with one whose public key is `new` would
/// strand a waiting request sealed to the one it has.
pub(crate) fn sealed_to_other(c: &Connection, uid: &str, new: &[u8]) -> Result<bool, AppError> {
    let have = public_key(c, uid)?;
    if have.is_none() || have.as_deref() == Some(new) {
        return Ok(false);
    }
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM approval_boxes b
         JOIN approval_requests q ON q.id = b.request_id
         WHERE b.user_id = ?1 AND b.key IS NOT NULL AND q.state = 'waiting')",
        [uid],
        |r| r.get(0),
    )?)
}

/// What a scheduled run does about approvals.
pub(crate) enum Gate {
    /// Run it; when approved by a request, end that request after.
    Run(Option<String>),
    /// Wait: a request is waiting (or was just made).
    Wait,
    /// A rule holds it but nobody can approve: the run fails with this.
    Refused(String),
}

/// Before a scheduled run that does `details`: runs it when no rule
/// holds it or an approved request lets it; else makes a request (one at a
/// time per schedule), sealed to `uid`, who asks, and each approver.
pub(crate) async fn schedule_gate(
    state: &State,
    whose: &Whose,
    uid: &str,
    details: ServerDetails,
) -> Gate {
    let whose = whose.clone();
    let (u, s, host) = (uid.to_string(), details.schedule.to_string(), details.host);
    let found = state
        .db
        .call(move |c| {
            expire(c)?;
            let Some(rule) = holding_run(c, &whose, &u, host)? else {
                return Ok(None);
            };
            let open: Option<(String, String, Option<String>)> = c
                .query_row(
                    "SELECT id, state, bound FROM approval_requests WHERE schedule_id = ?1
                     AND rule_id = ?2 AND by_server = 1 AND state IN ('waiting', 'approved')
                     ORDER BY asked_at DESC LIMIT 1",
                    params![s, rule.id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(Some((rule, open)))
        })
        .await;
    let (rule, open) = match found {
        Ok(None) => return Gate::Run(None),
        Ok(Some(f)) => f,
        Err(e) => {
            tracing::warn!("could not check approvals for a scheduled run: {e}");
            return Gate::Wait;
        }
    };
    match open {
        // An approval is for exactly what was approved: the same commands
        // on the same host.
        Some((id, st, b)) if st == "approved" => {
            if b.as_deref() == Some(bound(&details).as_str()) {
                return Gate::Run(Some(id));
            }
            let r = state
                .db
                .call(move |c| set_state(c, &id, RState::Cancelled))
                .await;
            if let Err(e) = r {
                tracing::warn!("could not cancel a changed approval: {e}");
            }
            return Gate::Refused("Changed after it was approved".into());
        }
        Some(_) => return Gate::Wait,
        None => {}
    }
    let (u, uid_s) = (uid.to_string(), uid.to_string());
    let made = state
        .db
        .call(move |c| make_server_request(c, &u, &rule, &details))
        .await;
    match made {
        Ok(true) => {
            notify::wake(state);
            Gate::Wait
        }
        Ok(false) => {
            tracing::info!(user = %uid_s, "a held scheduled run: nobody can approve it");
            Gate::Refused("Held for approval, but nobody can approve it".into())
        }
        Err(e) => {
            tracing::warn!("could not ask for approval of a scheduled run: {e}");
            Gate::Wait
        }
    }
}

/// Makes a by-server request for a scheduled run; `false` when too few can
/// approve it.
fn make_server_request(
    c: &mut Connection,
    uid: &str,
    rule: &Rule,
    details: &ServerDetails,
) -> Result<bool, AppError> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let approvers = approver_ids(&tx, rule)?;
    let (others, me) = eligible(rule, &approvers, uid);
    // Who gets a box: the owner (to read it), then each other approver
    // with an identity.
    let mut to: Vec<(String, [u8; 32])> = Vec::new();
    for p in std::iter::once(uid.to_string()).chain(others) {
        if let Some(k) = public_key(&tx, &p)?
            && let Ok(k) = <[u8; 32]>::try_from(k.as_slice())
        {
            to.push((p, k));
        }
    }
    let owner_has_key = to.first().is_some_and(|(p, _)| p == uid);
    // The owner reads it (a box) but votes only as an approver with
    // self-approval on, and never when another device is needed: the
    // server asked, so no sign-in of theirs differs from the asking one.
    let owner_votes = me && !rule.other_device && owner_has_key;
    let voters = to.iter().filter(|(p, _)| p != uid).count() + usize::from(owner_votes);
    if voters < usize::from(rule.count) {
        return Ok(false);
    }
    let id = Uuid::new_v4();
    let json = serde_json::to_vec(details).map_err(AppError::internal)?;
    let keys: Vec<[u8; 32]> = to.iter().map(|(_, k)| *k).collect();
    let (sealed, boxes) = seal::seal_for(id, &json, &keys);
    let t = now_ms();
    let ids = id.to_string();
    tx.execute(
        "INSERT INTO approval_requests (id, user_id, session_id, device_name, rule_id, rule_name,
         kind, risky, host, sealed, own, asked_at, expires_at, count, self_ok, other_device, state,
         updated, by_server, schedule_id, bound)
         VALUES (?1, ?2, NULL, 'Server', ?3, ?4, ?5, 0, ?6, ?7, NULL, ?8, ?9, ?10, ?11, ?12,
         'waiting', ?8, 1, ?13, ?14)",
        params![
            ids,
            uid,
            rule.id.to_string(),
            rule.name,
            kind_str(ActionKind::Schedule),
            details.host.to_string(),
            sealed,
            t,
            t + rule.wait_secs * 1000,
            rule.count,
            rule.self_ok,
            rule.other_device,
            details.schedule.to_string(),
            bound(details),
        ],
    )?;
    let mut voters_list: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for ((p, _), b) in to.iter().zip(boxes) {
        let Some(b) = b else { continue };
        let voter = p != uid || owner_votes;
        tx.execute(
            "INSERT INTO approval_boxes (request_id, user_id, key, voter) VALUES (?1, ?2, ?3, ?4)",
            params![ids, p, b, voter],
        )?;
        if voter {
            voters_list.push((p.clone(), None));
        }
    }
    let email = email_of(&tx, uid)?;
    for (p, _) in &voters_list {
        let title = if p == uid {
            format!(
                "Your scheduled snippet \u{201c}{}\u{201d} waits for approval",
                details.name
            )
        } else {
            format!("{email} has a scheduled snippet waiting for approval")
        };
        notify::add(
            &tx,
            p,
            Kind::ApprovalRequest,
            &title,
            &About::link(link::APPROVALS),
        )?;
    }
    if !owner_votes {
        let title = format!(
            "Your scheduled snippet \u{201c}{}\u{201d} waits for approval",
            details.name
        );
        notify::add(
            &tx,
            uid,
            Kind::ApprovalResult,
            &title,
            &About::link(link::APPROVALS),
        )?;
    }
    tx.commit()?;
    Ok(true)
}

/// After a scheduled run an approval let through: Done or Failed.
pub(crate) async fn ran(state: &State, request: String, ok: bool) {
    let r = state
        .db
        .call(move |c| set_state(c, &request, if ok { RState::Done } else { RState::Failed }))
        .await;
    if let Err(e) = r {
        tracing::warn!("could not end an approval: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::approvals::{Approvers, DEFAULT_WAIT};

    fn rule(kinds: Vec<ActionKind>, risky_only: bool) -> Rule {
        Rule {
            id: Uuid::new_v4(),
            name: "r".into(),
            on: true,
            order: 0,
            owner: None,
            kinds,
            risky_only,
            scope: Scope::All,
            applies_to: vec![],
            approvers: Approvers {
                admins: true,
                people: vec![],
            },
            count: 1,
            self_ok: false,
            other_device: false,
            wait_secs: DEFAULT_WAIT,
        }
    }

    #[test]
    fn risky_only_holds_risky_docker_and_every_snippet() {
        let r = rule(vec![ActionKind::Docker, ActionKind::Snippet], true);
        assert!(holds_kind(&r, ActionKind::Docker, true));
        assert!(!holds_kind(&r, ActionKind::Docker, false));
        assert!(holds_kind(&r, ActionKind::Snippet, false));
        assert!(!holds_kind(&r, ActionKind::Service, true));
    }

    #[test]
    fn who_a_rule_applies_to() {
        let me = Uuid::new_v4();
        let mut r = rule(vec![ActionKind::Snippet], false);
        assert!(applies(&r, &me.to_string()));
        r.applies_to = vec![Uuid::new_v4()];
        assert!(!applies(&r, &me.to_string()));
        r.applies_to.push(me);
        assert!(applies(&r, &me.to_string()));
        r.owner = Some(Uuid::new_v4());
        assert!(
            !applies(&r, &me.to_string()),
            "someone else's personal rule"
        );
    }

    #[test]
    fn the_asker_counts_only_with_self_ok() {
        let mut r = rule(vec![ActionKind::Snippet], false);
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(eligible(&r, &ids, "a"), (vec!["b".to_string()], false));
        r.self_ok = true;
        assert_eq!(eligible(&r, &ids, "a"), (vec!["b".to_string()], true));
        assert!(!eligible(&r, &ids, "c").1);
    }
}
