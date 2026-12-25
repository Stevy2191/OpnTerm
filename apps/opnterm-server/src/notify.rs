// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notifications (#111): a short log of notices per user, which the apps
//! read (`GET /v1/notices`), and pushes through ntfy when an admin turned
//! that on (`/v1/admin/push`) and the user wants the kind
//! (`/v1/notify/settings`).
//!
//! An event only writes a row ([`add`], inside the caller's transaction or
//! with [`event`]); the pusher ([`spawn`]) sends unsent rows, so a slow or
//! down ntfy server never holds a request. A notice is pushed at most once
//! and never retried. Pushes carry a short title and the host's address,
//! never output, commands or credentials; in privacy mode only
//! [`PRIVATE_TITLE`]. The ntfy token or password is sealed with the
//! server's key and never logged.

use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State as S};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64E;
use opnterm_core::model::Host;
use opnterm_proto::notify::{
    CHOOSABLE, DEFAULT_URL, KEEP_DAYS, Kind, MAX_PER_USER, MAX_TITLE, Notice, NoticeList,
    NoticeQuery, NtfyAuth, PAGE_MAX, PRIVATE_TITLE, PushSettings, TestResult, UserSettings, link,
    topic_ok, url_ok,
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::sessions::whose::Whose;
use crate::{db, error::AppError, now};

const ON_SETTING: &str = "push_on";
const URL_SETTING: &str = "push_url";
const AUTH_SETTING: &str = "push_auth";
const SECRET_SETTING: &str = "push_secret";
/// What the secret is sealed for (the AAD).
const SECRET_AAD: &str = "ntfy";
/// How long one push may take.
const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the pusher looks without being woken.
const PUSH_EVERY: Duration = Duration::from_secs(15);
/// Notices sent per round of the pusher.
const PUSH_BATCH: usize = 50;
/// Longest secret and UnifiedPush endpoint taken.
const MAX_SECRET: usize = 512;
const MAX_ENDPOINT: usize = 512;

fn kind_str(k: Kind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "other".into())
}

fn kind_of(s: &str) -> Kind {
    serde_json::from_value(serde_json::Value::String(s.to_string())).unwrap_or(Kind::Other)
}

/// Cuts `t` to [`MAX_TITLE`] characters, without control characters.
fn clean(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
}

/// What a notice is about, for [`add`].
#[derive(Clone, Debug, Default)]
pub(crate) struct About {
    /// The host's address, as the server knows it.
    pub host: Option<String>,
    pub host_id: Option<Uuid>,
    pub link: Option<String>,
}

impl About {
    pub fn link(l: impl Into<String>) -> About {
        About {
            link: Some(l.into()),
            ..About::default()
        }
    }
}

/// Now in Unix milliseconds.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Puts a notice in `uid`'s log, to be pushed; call [`wake`] after the
/// transaction commits (or use [`event`]).
pub(crate) fn add(
    c: &Connection,
    uid: &str,
    kind: Kind,
    title: &str,
    about: &About,
) -> Result<Notice, AppError> {
    let n = Notice {
        id: Uuid::new_v4(),
        at: now_ms(),
        kind,
        title: clean(title),
        host: about.host.as_deref().map(clean),
        host_id: about.host_id,
        link: about.link.clone(),
    };
    c.execute(
        "INSERT INTO notices (id, user_id, at, kind, title, host, host_id, link)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            n.id.to_string(),
            uid,
            n.at,
            kind_str(kind),
            n.title,
            n.host,
            n.host_id.map(|h| h.to_string()),
            n.link
        ],
    )?;
    Ok(n)
}

/// The pusher should look now.
pub(crate) fn wake(state: &State) {
    state.pusher.notify_one();
}

/// Logs (and pushes) one notice for `uid`; failures are only logged, an
/// event never fails what caused it.
pub(crate) async fn event(state: &State, uid: &str, kind: Kind, title: String, about: About) {
    work_event(state, &Whose::Account(uid.into()), kind, title, about).await;
}

/// [`event`] for each person the work of `whose` concerns.
pub(crate) async fn work_event(
    state: &State,
    whose: &Whose,
    kind: Kind,
    title: String,
    about: About,
) {
    let whose = whose.clone();
    let r = state
        .db
        .call(move |c| {
            for uid in whose.told(c)? {
                add(c, &uid, kind, &title, &about)?;
            }
            Ok(())
        })
        .await;
    match r {
        Ok(()) => wake(state),
        Err(e) => tracing::warn!("could not keep a notice: {e}"),
    }
}

/// A new sign-in to `uid`'s account, from the device it named.
pub(crate) fn signed_in(c: &Connection, uid: &str, device: &str) -> Result<(), AppError> {
    let device = clean(device);
    let title = match device.trim() {
        "" => "New sign-in to your OpnTerm account".to_string(),
        d => format!("New sign-in to your OpnTerm account from {d}"),
    };
    add(c, uid, Kind::SignIn, &title, &About::link(link::ACCOUNT)).map(|_| ())
}

/// A monitored host's alert (#111): logs "needs attention" when it starts
/// and "back to normal" when it ends, once each, going by the last such
/// notice for the host (so a restart does not repeat it).
/// Each person it concerns is told by themselves, so someone who turned
/// notices back on hears of an alert that began before.
pub(crate) fn host_state(
    c: &Connection,
    whose: &Whose,
    host: Uuid,
    address: &str,
    needs: Option<&str>,
) -> Result<bool, AppError> {
    let mut any = false;
    for uid in whose.told(c)? {
        any |= tell_host_state(c, &uid, host, address, needs)?;
    }
    Ok(any)
}

fn tell_host_state(
    c: &Connection,
    uid: &str,
    host: Uuid,
    address: &str,
    needs: Option<&str>,
) -> Result<bool, AppError> {
    let alerting = alert_of(c, uid, host)?.is_some();
    let name = address;
    let about = About {
        host: Some(address.into()),
        host_id: Some(host),
        link: Some(link::host(host)),
    };
    match needs {
        Some(why) if !alerting => {
            add(
                c,
                uid,
                Kind::HostAlert,
                &format!("{name} needs attention: {why}"),
                &about,
            )?;
            Ok(true)
        }
        None if alerting => {
            add(
                c,
                uid,
                Kind::HostOk,
                &format!("{name} is back to normal"),
                &about,
            )?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// The title of `host`'s alert, while its last such notice is one.
fn alert_of(c: &Connection, uid: &str, host: Uuid) -> Result<Option<String>, AppError> {
    let last: Option<(String, String)> = c
        .query_row(
            "SELECT kind, title FROM notices WHERE user_id = ?1 AND host_id = ?2
             AND kind IN ('host_alert', 'host_ok') ORDER BY at DESC, rowid DESC LIMIT 1",
            params![uid, host.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(last
        .filter(|(kind, _)| kind == "host_alert")
        .map(|(_, t)| t))
}

/// What the notice of a host key nobody trusted yet says.
pub(crate) const HOST_KEY: &str = "the host key is new or changed";
pub(crate) const HOST_KEY_NEXT: &str = "Connect once from an app to check it.";

/// The work on `host` met a key that is new or changed (`trusted` false):
/// one notice, until it connects again. Failures are only logged.
pub(crate) async fn host_key(state: &State, whose: &Whose, host: &Host, trusted: bool) {
    let (whose, id) = (whose.clone(), host.id.0);
    // Short enough that the title is never cut before what it says.
    let name: String = host.name.chars().take(48).collect();
    let address = host.address.trim().to_string();
    let r = state
        .db
        .call(move |c| {
            let about = About {
                host: Some(address),
                host_id: Some(id),
                link: Some(link::host(id)),
            };
            let (kind, title) = if trusted {
                (Kind::HostOk, format!("{name} is back to normal"))
            } else {
                let title = format!("{name}: {HOST_KEY}. {HOST_KEY_NEXT}");
                (Kind::HostAlert, title)
            };
            let mut any = false;
            for u in whose.told(c)? {
                let told = alert_of(c, &u, id)?.is_some_and(|t| t.contains(HOST_KEY));
                if told == trusted {
                    add(c, &u, kind, &title, &about)?;
                    any = true;
                }
            }
            Ok(any)
        })
        .await;
    match r {
        Ok(true) => wake(state),
        Ok(false) => {}
        Err(e) => tracing::warn!("could not keep a notice: {e}"),
    }
}

/// Drops notices past [`KEEP_DAYS`] and, per user, past [`MAX_PER_USER`].
pub(crate) fn sweep(c: &Connection) -> Result<usize, AppError> {
    let old = c.execute(
        "DELETE FROM notices WHERE at < ?1",
        [now() * 1000 - KEEP_DAYS * 24 * 60 * 60 * 1000],
    )?;
    let over = c.execute(
        "DELETE FROM notices WHERE rowid IN (
             SELECT rowid FROM (
                 SELECT rowid, ROW_NUMBER() OVER (PARTITION BY user_id ORDER BY at DESC, rowid DESC)
                 AS n FROM notices)
             WHERE n > ?1)",
        [MAX_PER_USER as i64],
    )?;
    Ok(old + over)
}

// ----- Settings -----

/// The admin's settings, with the secret opened.
struct Push {
    on: bool,
    url: String,
    auth: NtfyAuth,
    secret: Option<Zeroizing<String>>,
}

fn read_push(c: &Connection, key: &[u8; 32]) -> Result<Push, AppError> {
    let auth = db::get_text_setting(c, AUTH_SETTING)?
        .and_then(|a| serde_json::from_str(&a).ok())
        .unwrap_or_default();
    let secret = db::get_text_setting(c, SECRET_SETTING)?
        .and_then(|s| B64E.decode(s).ok())
        .and_then(|b| crate::totp::unseal(key, SECRET_AAD, &b).ok())
        .and_then(|p| String::from_utf8(p.to_vec()).ok())
        .map(Zeroizing::new);
    Ok(Push {
        on: db::get_setting_or(c, ON_SETTING, false)?,
        url: db::get_text_setting(c, URL_SETTING)?.unwrap_or_else(|| DEFAULT_URL.into()),
        auth,
        secret,
    })
}

fn push_view(c: &Connection) -> Result<PushSettings, AppError> {
    Ok(PushSettings {
        on: db::get_setting_or(c, ON_SETTING, false)?,
        url: db::get_text_setting(c, URL_SETTING)?.unwrap_or_else(|| DEFAULT_URL.into()),
        auth: db::get_text_setting(c, AUTH_SETTING)?
            .and_then(|a| serde_json::from_str(&a).ok())
            .unwrap_or_default(),
        has_secret: db::get_text_setting(c, SECRET_SETTING)?.is_some(),
        secret: None,
    })
}

fn put_text(c: &Connection, k: &str, v: &str) -> Result<(), AppError> {
    c.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![k, v],
    )?;
    Ok(())
}

/// `GET /v1/admin/push`.
pub async fn get_push(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<PushSettings>, AppError> {
    Ok(Json(state.db.call(|c| push_view(c)).await?))
}

/// `PUT /v1/admin/push`: `secret: None` keeps the saved one; with no
/// sign-in (`auth: none`) the saved one is dropped.
pub async fn put_push(
    S(state): S<State>,
    _admin: AdminUser,
    ApiJson(req): ApiJson<PushSettings>,
) -> Result<Json<PushSettings>, AppError> {
    let url = req.url.trim().trim_end_matches('/').to_string();
    if !url_ok(&url) {
        return Err(AppError::bad_request(
            "the ntfy server must be an http:// or https:// address, without a topic",
        ));
    }
    if let NtfyAuth::Password { user } = &req.auth
        && (user.is_empty() || user.len() > 100 || user.contains(':'))
    {
        return Err(AppError::bad_request("the ntfy user name is not valid"));
    }
    if req
        .secret
        .as_ref()
        .is_some_and(|s| s.len() > MAX_SECRET || s.chars().any(char::is_control))
    {
        return Err(AppError::bad_request("the token or password is not valid"));
    }
    let sealed = req.secret.as_ref().filter(|s| !s.is_empty()).map(|s| {
        B64E.encode(crate::totp::seal(
            &state.keys.push_seal,
            SECRET_AAD,
            s.as_bytes(),
        ))
    });
    let s = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            put_text(&tx, ON_SETTING, if req.on { "true" } else { "false" })?;
            put_text(&tx, URL_SETTING, &url)?;
            put_text(
                &tx,
                AUTH_SETTING,
                &serde_json::to_string(&req.auth).unwrap_or_default(),
            )?;
            if req.auth == NtfyAuth::None || req.secret.as_deref() == Some("") {
                tx.execute("DELETE FROM settings WHERE key = ?1", [SECRET_SETTING])?;
            } else if let Some(s) = sealed {
                put_text(&tx, SECRET_SETTING, &s)?;
            }
            let v = push_view(&tx)?;
            tx.commit()?;
            Ok(v)
        })
        .await?;
    tracing::info!(on = s.on, "push settings changed");
    Ok(Json(s))
}

/// A long random topic ("opnterm-" and 24 letters and digits).
fn new_topic() -> String {
    const ABC: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let bytes = crate::crypto::random_bytes::<24>();
    let tail: String = bytes
        .iter()
        .map(|b| ABC[*b as usize % ABC.len()] as char)
        .collect();
    format!("opnterm-{tail}")
}

/// The user's choices; made (with a new topic and the default kinds) the
/// first time.
fn user_row(
    c: &Connection,
    uid: &str,
) -> Result<(String, Vec<Kind>, bool, Option<String>), AppError> {
    let row = c
        .query_row(
            "SELECT topic, kinds, private, unified_push FROM notify_settings WHERE user_id = ?1",
            [uid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    match row {
        Some((topic, kinds, private, up)) => {
            let kinds: Vec<String> = serde_json::from_str(&kinds).unwrap_or_default();
            Ok((
                topic,
                kinds.iter().map(|k| kind_of(k)).collect(),
                private,
                up,
            ))
        }
        None => {
            let topic = new_topic();
            let kinds: Vec<Kind> = CHOOSABLE
                .iter()
                .copied()
                .filter(|k| k.on_by_default())
                .collect();
            let json: Vec<String> = kinds.iter().map(|k| kind_str(*k)).collect();
            c.execute(
                "INSERT INTO notify_settings (user_id, topic, kinds) VALUES (?1, ?2, ?3)",
                params![uid, topic, serde_json::to_string(&json).unwrap_or_default()],
            )?;
            Ok((topic, kinds, false, None))
        }
    }
}

fn user_view(c: &Connection, uid: &str) -> Result<UserSettings, AppError> {
    let (topic, kinds, private, up) = user_row(c, uid)?;
    let push = push_view(c)?;
    Ok(UserSettings {
        topic,
        kinds,
        private,
        push_on: push.on,
        server_url: Some(push.url),
        protected: push.auth != NtfyAuth::None,
        unified_push: up,
    })
}

/// `GET /v1/notify/settings`.
pub async fn get_settings(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<UserSettings>, AppError> {
    let uid = user.uid;
    Ok(Json(state.db.call(move |c| user_view(c, &uid)).await?))
}

/// A UnifiedPush endpoint the server may post to: on the admin's ntfy
/// server, so a user can't make the server post anywhere else.
fn endpoint_ok(endpoint: &str, server: &str) -> bool {
    endpoint.len() <= MAX_ENDPOINT
        && endpoint
            .strip_prefix(server)
            .is_some_and(|rest| rest.starts_with('/') && !rest.contains(['@', '#', ' ']))
        && !endpoint.chars().any(char::is_control)
}

/// `PUT /v1/notify/settings`: the topic, kinds, privacy and the phone's
/// UnifiedPush endpoint (`None` keeps it, `""` removes it).
pub async fn put_settings(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<UserSettings>,
) -> Result<Json<UserSettings>, AppError> {
    if !topic_ok(&req.topic) {
        return Err(AppError::bad_request(
            "a topic is 12 to 64 letters, digits, - or _",
        ));
    }
    let kinds: Vec<String> = req
        .kinds
        .iter()
        .filter(|k| CHOOSABLE.contains(k))
        .map(|k| kind_str(*k))
        .collect();
    let uid = user.uid;
    let s = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            user_row(&tx, &uid)?;
            let server = push_view(&tx)?.url;
            if let Some(up) = &req.unified_push {
                if !up.is_empty() && !endpoint_ok(up, &server) {
                    return Err(AppError::bad_request(
                        "the UnifiedPush endpoint must be on this server's ntfy server",
                    ));
                }
                tx.execute(
                    "UPDATE notify_settings SET unified_push = ?2 WHERE user_id = ?1",
                    params![uid, (!up.is_empty()).then_some(up)],
                )?;
            }
            tx.execute(
                "UPDATE notify_settings SET topic = ?2, kinds = ?3, private = ?4 WHERE user_id = ?1",
                params![
                    uid,
                    req.topic,
                    serde_json::to_string(&kinds).unwrap_or_default(),
                    req.private
                ],
            )?;
            let v = user_view(&tx, &uid)?;
            tx.commit()?;
            Ok(v)
        })
        .await?;
    Ok(Json(s))
}

/// `GET /v1/notices?after=<ms>`: newest first, from `after` on (those at
/// `after` too: the apps skip ids they have, and none made in the same
/// millisecond is missed).
pub async fn list(
    S(state): S<State>,
    user: AuthUser,
    Query(q): Query<NoticeQuery>,
) -> Result<Json<NoticeList>, AppError> {
    let uid = user.uid;
    let notices = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT id, at, kind, title, host, host_id, link FROM notices
                 WHERE user_id = ?1 AND at >= ?2 ORDER BY at DESC, rowid DESC LIMIT ?3",
            )?;
            let rows = st.query_map(
                params![uid, q.after.unwrap_or(i64::MIN), PAGE_MAX as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                },
            )?;
            let mut out = Vec::new();
            for r in rows {
                let (id, at, kind, title, host, host_id, link) = r?;
                let Ok(id) = Uuid::parse_str(&id) else {
                    continue;
                };
                out.push(Notice {
                    id,
                    at,
                    kind: kind_of(&kind),
                    title,
                    host,
                    host_id: host_id.and_then(|h| Uuid::parse_str(&h).ok()),
                    link,
                });
            }
            Ok(out)
        })
        .await?;
    Ok(Json(NoticeList { notices }))
}

// ----- Sending -----

/// Where one notice goes and what it says.
struct Outgoing {
    notice: Notice,
    topic: String,
    private: bool,
    unified_push: Option<String>,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("OpnTerm-Server/", env!("CARGO_PKG_VERSION")))
        .timeout(PUSH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "the server could not set up a connection".to_string())
}

/// The text a push shows.
fn message(n: &Notice, private: bool) -> String {
    if private {
        return PRIVATE_TITLE.to_string();
    }
    n.title.clone()
}

/// Sends one notice to ntfy (and to the phone's UnifiedPush endpoint).
/// The error is a plain sentence, without the secret.
async fn send(http: &reqwest::Client, push: &Push, o: &Outgoing) -> Result<(), String> {
    let kind = if o.private {
        Kind::Other
    } else {
        o.notice.kind
    };
    let text = message(&o.notice, o.private);
    let auth = |rb: reqwest::RequestBuilder| match (&push.auth, &push.secret) {
        (NtfyAuth::Token, Some(t)) => rb.bearer_auth(t.as_str()),
        (NtfyAuth::Password { user }, Some(p)) => rb.basic_auth(user, Some(p.as_str())),
        _ => rb,
    };
    let url = format!("{}/{}", push.url.trim_end_matches('/'), o.topic);
    let mut rb = http
        .post(&url)
        .header("Title", "OpnTerm")
        .header("Priority", o.notice.kind.priority().to_string())
        .header("Tags", kind.tags())
        .body(text.clone());
    if let Some(l) = o.notice.link.as_ref().filter(|_| !o.private) {
        rb = rb.header("Click", l);
    } else {
        rb = rb.header("Click", link::NOTICES);
    }
    let r = auth(rb).send().await;
    let ntfy = match r {
        Ok(r) if r.status().is_success() => Ok(()),
        Ok(r) if r.status().as_u16() == 401 || r.status().as_u16() == 403 => {
            Err("the ntfy server refused the token or password".to_string())
        }
        Ok(r) => Err(format!("the ntfy server answered {}", r.status().as_u16())),
        Err(e) if e.is_timeout() => Err("the ntfy server did not answer in time".to_string()),
        Err(_) => Err("the server could not reach the ntfy server".to_string()),
    };
    if let Some(ep) = &o.unified_push {
        // The app reads the notice from this (it opens the link itself).
        let body = if o.private {
            serde_json::json!({ "title": text, "link": link::NOTICES })
        } else {
            serde_json::json!({
                "title": text,
                "kind": kind_str(o.notice.kind),
                "link": o.notice.link,
                "host_id": o.notice.host_id,
            })
        };
        let r = auth(http.post(ep)).body(body.to_string()).send().await;
        if !r.is_ok_and(|r| r.status().is_success()) {
            tracing::warn!("a UnifiedPush delivery failed");
        }
    }
    ntfy
}

/// Unsent notices with where they go (`None`: not pushed, only marked).
#[allow(clippy::type_complexity)]
fn due(c: &Connection) -> Result<Vec<(String, Option<Outgoing>)>, AppError> {
    let mut st = c.prepare(
        "SELECT n.id, n.user_id, n.at, n.kind, n.title, n.host, n.host_id, n.link,
                s.topic, s.kinds, s.private, s.unified_push
         FROM notices n LEFT JOIN notify_settings s ON s.user_id = n.user_id
         WHERE n.pushed = 0 ORDER BY n.at LIMIT ?1",
    )?;
    let rows = st.query_map([PUSH_BATCH as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, Option<String>>(8)?,
            r.get::<_, Option<String>>(9)?,
            r.get::<_, Option<bool>>(10)?,
            r.get::<_, Option<String>>(11)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (id, at, kind, title, host, host_id, link, topic, kinds, private, up) = r?;
        let kind = kind_of(&kind);
        // A user without settings never chose a topic: nothing to push to.
        let wanted = kinds
            .as_deref()
            .and_then(|k| serde_json::from_str::<Vec<String>>(k).ok())
            .is_some_and(|ks| ks.iter().any(|k| kind_of(k) == kind));
        let out_one = match (topic, wanted, Uuid::parse_str(&id)) {
            (Some(topic), true, Ok(nid)) => Some(Outgoing {
                notice: Notice {
                    id: nid,
                    at,
                    kind,
                    title,
                    host,
                    host_id: host_id.and_then(|h| Uuid::parse_str(&h).ok()),
                    link,
                },
                topic,
                private: private.unwrap_or(false),
                unified_push: up,
            }),
            _ => None,
        };
        out.push((id, out_one));
    }
    Ok(out)
}

/// One round: sends what is due (when push is on) and marks it pushed.
/// Returns how many notices it dealt with.
pub(crate) async fn push_round(state: &State) -> Result<usize, AppError> {
    let key = state.keys.push_seal.clone();
    let (push, due) = state
        .db
        .call(move |c| Ok((read_push(c, &key)?, due(c)?)))
        .await?;
    if due.is_empty() {
        return Ok(0);
    }
    let http = client().map_err(AppError::internal)?;
    let n = due.len();
    let ids: Vec<String> = due.iter().map(|(id, _)| id.clone()).collect();
    for (_, o) in &due {
        let Some(o) = o.as_ref().filter(|_| push.on) else {
            continue;
        };
        if let Err(e) = send(&http, &push, o).await {
            tracing::warn!("a push was not delivered: {e}");
        }
    }
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            for id in &ids {
                tx.execute("UPDATE notices SET pushed = 1 WHERE id = ?1", [id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(n)
}

/// Runs the pusher (woken by [`wake`], else every [`PUSH_EVERY`]) and the
/// hourly sweep.
pub fn spawn(state: State) {
    let s = state.clone();
    tokio::spawn(async move {
        loop {
            let _ = tokio::time::timeout(PUSH_EVERY, s.pusher.notified()).await;
            // Rounds until nothing is left (a batch at a time).
            while let Ok(1..) = push_round(&s).await {}
        }
    });
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
        loop {
            tick.tick().await;
            if let Err(e) = state.db.call(|c| sweep(c)).await {
                tracing::warn!("notice sweep failed: {e}");
            }
            if let Err(e) = state.db.call(|c| crate::approvals::sweep(c)).await {
                tracing::warn!("approvals sweep failed: {e}");
            }
        }
    });
}

/// `POST /v1/notify/test`: a test notice to the caller, sent now with the
/// saved settings; says whether it went through and if not, why.
pub async fn test(S(state): S<State>, user: AuthUser) -> Result<Json<TestResult>, AppError> {
    let key = state.keys.push_seal.clone();
    let uid = user.uid.clone();
    let (push, settings, notice) = state
        .db
        .call(move |c| {
            let push = read_push(c, &key)?;
            let settings = user_row(c, &uid)?;
            let n = add(
                c,
                &uid,
                Kind::Test,
                "Test notification from OpnTerm",
                &About::link(link::NOTICES),
            )?;
            c.execute(
                "UPDATE notices SET pushed = 1 WHERE id = ?1",
                [n.id.to_string()],
            )?;
            Ok((push, settings, n))
        })
        .await?;
    if !push.on {
        return Ok(Json(TestResult {
            pushed: false,
            error: Some("Push with ntfy is off on this server.".into()),
        }));
    }
    let (topic, _, private, up) = settings;
    let o = Outgoing {
        notice,
        topic,
        private,
        unified_push: up,
    };
    let r = match client() {
        Ok(http) => send(&http, &push, &o).await,
        Err(e) => Err(e),
    };
    Ok(Json(match r {
        Ok(()) => TestResult {
            pushed: true,
            error: None,
        },
        Err(e) => {
            let mut e = e;
            if let Some(first) = e.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            TestResult {
                pushed: false,
                error: Some(format!("{e}.")),
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::db::open(dir.path(), &dir.path().join("x.db")).unwrap();
        for u in ["u", "v"] {
            c.execute(
                "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p,
                                    vault_header, created)
                 VALUES (?1, ?1 || '@b.c', 'h', x'00', 8, 1, 1, x'01', 1)",
                [u],
            )
            .unwrap();
        }
        (dir, c)
    }

    fn kinds(c: &Connection, uid: &str) -> Vec<String> {
        let mut st = c
            .prepare("SELECT kind FROM notices WHERE user_id = ?1 ORDER BY at, rowid")
            .unwrap();
        st.query_map([uid], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn a_host_alert_starts_and_ends_once() {
        let (_d, c) = db();
        let h = Uuid::new_v4();
        let (u, v) = (Whose::Account("u".into()), Whose::Account("v".into()));
        assert!(host_state(&c, &u, h, "10.0.0.5", Some("it is down")).unwrap());
        assert!(!host_state(&c, &u, h, "10.0.0.5", Some("disk / is 96% full")).unwrap());
        assert!(host_state(&c, &u, h, "10.0.0.5", None).unwrap());
        assert!(!host_state(&c, &u, h, "10.0.0.5", None).unwrap());
        // Another user's host of the same id is their own.
        assert!(!host_state(&c, &v, h, "10.0.0.5", None).unwrap());
        assert_eq!(kinds(&c, "u"), ["host_alert", "host_ok"]);
        let title: String = c
            .query_row(
                "SELECT title FROM notices WHERE kind = 'host_alert'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "10.0.0.5 needs attention: it is down");
    }

    #[test]
    fn the_log_keeps_30_days_and_200_a_user() {
        let (_d, c) = db();
        for _ in 0..(MAX_PER_USER + 5) {
            add(&c, "u", Kind::SignIn, "x", &About::default()).unwrap();
        }
        add(&c, "v", Kind::SignIn, "y", &About::default()).unwrap();
        c.execute("UPDATE notices SET at = 0 WHERE user_id = 'v'", [])
            .unwrap();
        assert_eq!(sweep(&c).unwrap(), 6);
        assert_eq!(kinds(&c, "u").len() as u64, MAX_PER_USER);
        assert!(kinds(&c, "v").is_empty());
    }

    #[test]
    fn titles_are_short_and_plain() {
        let long = format!("a\u{7}b{}", "x".repeat(500));
        assert_eq!(clean(&long).chars().count(), MAX_TITLE);
        assert!(clean(&long).starts_with("ab"));
    }

    #[test]
    fn unified_push_stays_on_the_ntfy_server() {
        let s = "https://ntfy.example.org";
        assert!(endpoint_ok("https://ntfy.example.org/upAbc?up=1", s));
        assert!(!endpoint_ok("https://ntfy.example.org.evil.com/x", s));
        assert!(!endpoint_ok("https://ntfy.example.org@evil.com/x", s));
        assert!(!endpoint_ok("https://other.org/x", s));
    }
}
