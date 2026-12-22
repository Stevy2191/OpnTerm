// SPDX-License-Identifier: GPL-3.0-or-later
//! A recording fake server for the flow tests.
#![allow(dead_code, unused_imports)]

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use opnterm_proto::{ApiError, ErrorCode, paths};
pub use opnterm_sync::testing::{Recorded, assert_nothing_secret, text_forms};
use opnterm_sync::{Method, SyncError, Transport};
use opnterm_vault::KdfParams;
use serde_json::{Value, json};

pub const PASSWORD: &str = "Tr0ub4dor&3-correct-horse-battery";
pub const TOTP_CODE: &str = "123456";
pub const SETUP_TOKEN: &str = "setupTOKENsetupTOKENsetupTOKEN01";
pub const INVITE_TOKEN: &str = "inviteTOKENinviteTOKENinviteTOK01";

/// Cheap Argon2 parameters so tests stay fast.
pub fn kdf() -> KdfParams {
    KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    }
}

#[derive(Clone)]
struct User {
    id: String,
    salt: String,
    kdf: Value,
    auth_key: String,
    header: String,
    totp: bool,
    admin: bool,
    disabled: bool,
}

#[derive(Default)]
struct State {
    users: HashMap<String, User>,
    setup_token: Option<String>,
    invites: HashSet<String>,
    registration_open: bool,
    require_2fa: bool,
    /// challenge -> (email, is setup challenge)
    challenges: HashMap<String, (String, bool)>,
    refresh: HashMap<String, String>,
    access: HashMap<String, String>,
    next: u64,
    requests: Vec<Recorded>,
    api_version: u32,
    access_ttl: u64,
    /// The next response for a path, instead of the normal handling.
    canned: HashMap<String, (u16, Value)>,
    /// Paths whose next request is handled but whose answer is lost.
    dropped: HashSet<String>,
}

/// An in-memory stand-in for the server that records every request.
pub struct FakeServer {
    state: Mutex<State>,
}

fn err(code: ErrorCode, retry_after: Option<u64>) -> (u16, Value) {
    (
        code.http_status(),
        serde_json::to_value(ApiError {
            code,
            message: format!("{code:?}"),
            retry_after,
            key_fp: None,
        })
        .unwrap(),
    )
}

impl Default for FakeServer {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeServer {
    pub fn new() -> FakeServer {
        FakeServer {
            state: Mutex::new(State {
                setup_token: Some(SETUP_TOKEN.into()),
                api_version: opnterm_proto::API_VERSION,
                access_ttl: 900,
                ..Default::default()
            }),
        }
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().requests.clone()
    }

    pub fn clear_requests(&self) {
        self.state.lock().unwrap().requests.clear();
    }

    pub fn set_api_version(&self, v: u32) {
        self.state.lock().unwrap().api_version = v;
    }

    pub fn set_require_2fa(&self, on: bool) {
        self.state.lock().unwrap().require_2fa = on;
    }

    pub fn set_access_ttl(&self, secs: u64) {
        self.state.lock().unwrap().access_ttl = secs;
    }

    pub fn add_invite(&self, t: &str) {
        self.state.lock().unwrap().invites.insert(t.into());
    }

    pub fn enable_totp(&self, email: &str) {
        self.state
            .lock()
            .unwrap()
            .users
            .get_mut(email)
            .unwrap()
            .totp = true;
    }

    /// Answer the next request to `path` with this, whatever it is.
    pub fn can(&self, path: &str, status: u16, body: Value) {
        self.state
            .lock()
            .unwrap()
            .canned
            .insert(path.into(), (status, body));
    }

    /// Handle the next request to `path`, then lose the answer (the client
    /// sees a network error).
    pub fn drop_response(&self, path: &str) {
        self.state.lock().unwrap().dropped.insert(path.into());
    }

    pub fn revoke_all(&self) {
        let mut s = self.state.lock().unwrap();
        s.refresh.clear();
        s.access.clear();
    }

    pub fn live_refresh_tokens(&self) -> usize {
        self.state.lock().unwrap().refresh.len()
    }

    fn handle(
        &self,
        s: &mut State,
        method: Method,
        path: &str,
        body: &Value,
        bearer: Option<&str>,
    ) -> (u16, Value) {
        if let Some(c) = s.canned.remove(path) {
            return c;
        }
        let tok = |s: &mut State, prefix: &str| {
            s.next += 1;
            format!("{prefix}-{}", s.next)
        };
        let tokens = |s: &mut State, email: &str| {
            let a = tok(s, "access");
            let r = tok(s, "refresh");
            s.access.insert(a.clone(), email.into());
            s.refresh.insert(r.clone(), email.into());
            let u = &s.users[email];
            json!({
                "access_token": a,
                "access_expires_in": s.access_ttl,
                "refresh_token": r,
                "user": {"id": u.id, "email": email, "is_admin": u.admin, "totp_enabled": u.totp},
            })
        };
        let start = |s: &mut State, email: &str| -> Value {
            let u = s.users[email].clone();
            if u.totp {
                let c = tok(s, "challenge");
                s.challenges.insert(c.clone(), (email.into(), false));
                json!({"status": "totp_required", "challenge": c})
            } else if s.require_2fa {
                let c = tok(s, "setupchallenge");
                s.challenges.insert(c.clone(), (email.into(), true));
                json!({"status": "totp_setup_required", "challenge": c})
            } else {
                let mut t = tokens(s, email);
                t["status"] = json!("ok");
                t
            }
        };
        let str_of = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        match (method, path) {
            (Method::Get, paths::INFO) => (
                200,
                json!({"server_version": "0.3.0", "api_version": s.api_version,
                       "registration_open": s.registration_open,
                       "setup_needed": s.users.is_empty(), "require_2fa": s.require_2fa}),
            ),
            (Method::Post, paths::PRELOGIN) => {
                let email = str_of(body, "email");
                match s.users.get(&email) {
                    Some(u) => (200, json!({"salt": u.salt, "kdf": u.kdf})),
                    None => (
                        200,
                        json!({"salt": URL_SAFE_NO_PAD.encode([7u8; 16]),
                               "kdf": {"m_kib": 64, "t": 1, "p": 1}}),
                    ),
                }
            }
            (Method::Post, paths::REGISTER) => {
                let email = str_of(body, "email");
                if s.users.contains_key(&email) {
                    return err(ErrorCode::EmailTaken, None);
                }
                if s.users.is_empty() {
                    if body["setup_token"].as_str() != s.setup_token.as_deref() {
                        return err(ErrorCode::SetupTokenInvalid, None);
                    }
                } else if !s.registration_open {
                    let Some(inv) = body["invite_token"].as_str() else {
                        return err(ErrorCode::RegistrationClosed, None);
                    };
                    if !s.invites.remove(inv) {
                        return err(ErrorCode::InviteInvalid, None);
                    }
                }
                let id = uuid::Uuid::new_v4().to_string();
                s.users.insert(
                    email.clone(),
                    User {
                        id,
                        salt: str_of(body, "salt"),
                        kdf: body["kdf"].clone(),
                        auth_key: str_of(body, "auth_key"),
                        header: str_of(body, "vault_header"),
                        totp: false,
                        admin: s.users.is_empty(),
                        disabled: false,
                    },
                );
                (200, start(s, &email))
            }
            (Method::Post, paths::LOGIN) => {
                let email = str_of(body, "email");
                match s.users.get(&email) {
                    Some(u) if u.auth_key == str_of(body, "auth_key") => (200, start(s, &email)),
                    _ => err(ErrorCode::InvalidCredentials, None),
                }
            }
            (Method::Post, paths::LOGIN_TOTP) => {
                let c = str_of(body, "challenge");
                match s.challenges.get(&c).cloned() {
                    Some((email, false)) if str_of(body, "code") == TOTP_CODE => {
                        s.challenges.remove(&c);
                        let mut t = tokens(s, &email);
                        t["status"] = json!("ok");
                        (200, t)
                    }
                    Some(_) => err(ErrorCode::TotpInvalid, None),
                    None => err(ErrorCode::Unauthorized, None),
                }
            }
            (Method::Post, paths::TOTP_SETUP) => {
                let ok = match body["challenge"].as_str() {
                    Some(c) => matches!(s.challenges.get(c), Some((_, true))),
                    None => {
                        bearer.is_some_and(|b| s.access.contains_key(b))
                            && body["current_auth_key"].is_string()
                    }
                };
                if !ok {
                    return err(ErrorCode::Unauthorized, None);
                }
                (
                    200,
                    json!({"secret_base32": "JBSWY3DPEHPK3PXP",
                           "otpauth_url": "otpauth://totp/OpnTerm:me?secret=JBSWY3DPEHPK3PXP&issuer=OpnTerm"}),
                )
            }
            (Method::Post, paths::TOTP_CONFIRM) => {
                if str_of(body, "code") != TOTP_CODE {
                    return err(ErrorCode::TotpInvalid, None);
                }
                let codes: Vec<String> = (0..10).map(|i| format!("rc-{i}")).collect();
                match body["challenge"].as_str() {
                    Some(c) => {
                        let Some((email, true)) = s.challenges.remove(c) else {
                            return err(ErrorCode::Unauthorized, None);
                        };
                        s.users.get_mut(&email).unwrap().totp = true;
                        let t = tokens(s, &email);
                        (200, json!({"recovery_codes": codes, "tokens": t}))
                    }
                    None => {
                        let Some(email) = bearer.and_then(|b| s.access.get(b)).cloned() else {
                            return err(ErrorCode::Unauthorized, None);
                        };
                        s.users.get_mut(&email).unwrap().totp = true;
                        (200, json!({"recovery_codes": codes, "tokens": null}))
                    }
                }
            }
            (Method::Post, paths::TOKEN_REFRESH) => {
                let r = str_of(body, "refresh_token");
                match s.refresh.remove(&r) {
                    Some(email) => (200, tokens(s, &email)),
                    None => err(ErrorCode::Unauthorized, None),
                }
            }
            (Method::Post, paths::LOGOUT) => {
                s.refresh.remove(&str_of(body, "refresh_token"));
                (200, json!({}))
            }
            (Method::Get, paths::ACCOUNT_VAULT) => {
                let Some(email) = bearer.and_then(|b| s.access.get(b)).cloned() else {
                    return err(ErrorCode::Unauthorized, None);
                };
                let u = &s.users[&email];
                (
                    200,
                    json!({"vault_header": u.header, "salt": u.salt, "kdf": u.kdf}),
                )
            }
            (Method::Post, paths::ACCOUNT_PASSWORD) => {
                let Some(email) = bearer.and_then(|b| s.access.get(b)).cloned() else {
                    return err(ErrorCode::Unauthorized, None);
                };
                if s.users[&email].auth_key != str_of(body, "current_auth_key") {
                    return err(ErrorCode::InvalidCredentials, None);
                }
                let u = s.users.get_mut(&email).unwrap();
                u.auth_key = str_of(body, "new_auth_key");
                u.salt = str_of(body, "new_salt");
                u.kdf = body["new_kdf"].clone();
                u.header = str_of(body, "new_vault_header");
                // Other sessions of the user end; this one stays.
                let keep = bearer.unwrap().to_string();
                s.access.retain(|a, e| *e != email || *a == keep);
                s.refresh.retain(|_, e| *e != email);
                (200, json!({}))
            }
            (Method::Post, paths::TOTP_DISABLE) => {
                let Some(email) = bearer.and_then(|b| s.access.get(b)).cloned() else {
                    return err(ErrorCode::Unauthorized, None);
                };
                if s.require_2fa {
                    return err(ErrorCode::TwoFactorRequired, None);
                }
                if !s.users[&email].totp {
                    let mut e = err(ErrorCode::BadRequest, None);
                    e.1["message"] = json!("two-factor is not on");
                    return e;
                }
                if s.users[&email].auth_key != str_of(body, "current_auth_key") {
                    return err(ErrorCode::InvalidCredentials, None);
                }
                let code = str_of(body, "code");
                if code != TOTP_CODE && !code.starts_with("rc-") {
                    return err(ErrorCode::TotpInvalid, None);
                }
                s.users.get_mut(&email).unwrap().totp = false;
                (200, json!({}))
            }
            (_, p) if p.starts_with("/v1/admin/") => {
                let Some(email) = bearer.and_then(|b| s.access.get(b)).cloned() else {
                    return err(ErrorCode::Unauthorized, None);
                };
                if s.users[&email].disabled {
                    return err(ErrorCode::AccountDisabled, None);
                }
                if !s.users[&email].admin {
                    return err(ErrorCode::Forbidden, None);
                }
                match (method, p) {
                    (Method::Get, paths::ADMIN_SETTINGS) => (
                        200,
                        json!({"registration_open": s.registration_open,
                               "require_2fa": s.require_2fa}),
                    ),
                    (Method::Put, paths::ADMIN_SETTINGS) => {
                        s.registration_open = body["registration_open"].as_bool().unwrap();
                        s.require_2fa = body["require_2fa"].as_bool().unwrap();
                        (
                            200,
                            json!({"registration_open": s.registration_open,
                                   "require_2fa": s.require_2fa}),
                        )
                    }
                    (Method::Post, paths::ADMIN_INVITES) => {
                        s.next += 1;
                        let t = format!("inviteTOKENinviteTOKENinvite{:05}", s.next);
                        s.invites.insert(t.clone());
                        (
                            200,
                            json!({"token": t, "url": format!("https://fake/invite/{t}"),
                                   "expires_at": 1_800_000_000i64}),
                        )
                    }
                    (Method::Get, paths::ADMIN_USERS) => {
                        let mut users: Vec<_> = s.users.iter().collect();
                        users.sort_by_key(|(e, _)| (*e).clone());
                        let users: Vec<Value> = users
                            .into_iter()
                            .map(|(e, u)| {
                                json!({"id": u.id, "email": e, "is_admin": u.admin,
                                       "totp_enabled": u.totp, "disabled": u.disabled,
                                       "created_at": 1_700_000_000i64})
                            })
                            .collect();
                        (200, json!({ "users": users }))
                    }
                    (Method::Post, p) if p.ends_with("/disable") => {
                        let id = p
                            .trim_start_matches("/v1/admin/users/")
                            .trim_end_matches("/disable")
                            .to_string();
                        if s.users[&email].id == id {
                            return err(ErrorCode::BadRequest, None);
                        }
                        let Some((target, u)) = s.users.iter_mut().find(|(_, u)| u.id == id) else {
                            return err(ErrorCode::NotFound, None);
                        };
                        u.disabled = body["disabled"].as_bool().unwrap();
                        if u.disabled {
                            let target = target.clone();
                            s.refresh.retain(|_, e| *e != target);
                            s.access.retain(|_, e| *e != target);
                        }
                        (200, json!({}))
                    }
                    _ => err(ErrorCode::NotFound, None),
                }
            }
            _ => err(ErrorCode::NotFound, None),
        }
    }
}

impl Transport for FakeServer {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> Result<(u16, Value), SyncError> {
        let mut s = self.state.lock().unwrap();
        s.requests.push(Recorded {
            method,
            path: path.into(),
            body: body.clone(),
            bearer: bearer.map(str::to_string),
        });
        let body = body.unwrap_or(Value::Null);
        let r = self.handle(&mut s, method, path, &body, bearer);
        if s.dropped.remove(path) {
            return Err(SyncError::Network("connection reset".into()));
        }
        Ok(r)
    }
}
