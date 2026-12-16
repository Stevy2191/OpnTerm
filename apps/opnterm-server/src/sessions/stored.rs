// SPDX-License-Identifier: AGPL-3.0-or-later
//! Level 2: the credentials the server keeps ("credential kept on the
//! server"), so it can connect when no device is on (tunnels, monitoring,
//! scheduled snippets, and sessions started without a handoff).
//!
//! A kept credential is the bundle the app sealed, stored as it came: only
//! the sessions key opens it, and that key is never in the database or its
//! backups. It is opened in memory for each use and dropped after signing
//! in. The app replaces it each time it starts a session for the host (so
//! a changed password reaches the server), and it is deleted with
//! everything that uses it when the account loses the permission, the
//! account is disabled, or an admin turns level 2 off.
//!
//! Changing the sessions key: with the old one in
//! `OPNTERM_SESSIONS_KEY_PREVIOUS`, [`rotate`] seals everything kept again
//! to the new key when the server starts.

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::level2::{ScopeRequest, StoreRequest, Stored, StoredList};
use opnterm_proto::server_sessions::{self as ss, Level, Protocol, SealedBundle, Target};
use opnterm_proto::{Empty, ErrorCode};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use super::{SessionsKey, log, permitted, place};
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::now;

fn protocol_name(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "ssh",
        Protocol::Telnet => "telnet",
    }
}

fn protocol_of(s: &str) -> Protocol {
    if s == "telnet" {
        Protocol::Telnet
    } else {
        Protocol::Ssh
    }
}

fn host_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

fn hops(t: &Target) -> usize {
    1 + t.jump.as_deref().map_or(0, hops)
}

fn the_key(state: &State) -> Result<&SessionsKey, AppError> {
    state
        .sessions_key
        .as_ref()
        .ok_or(AppError::code(ErrorCode::ServerSessionsOff))
}

/// `PUT /v1/server-sessions/stored/{host}`.
pub async fn put(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
    ApiJson(req): ApiJson<StoreRequest>,
) -> Result<Json<Empty>, AppError> {
    let host = host_id(&host)?;
    let b = &req.bundle;
    if b.user.to_string() != user.uid || b.host != host {
        return Err(AppError::Api(
            ErrorCode::Forbidden,
            "the bundle is for another account or host",
        ));
    }
    if b.level != Level::Stored {
        return Err(AppError::bad_request("only level 2 credentials are kept"));
    }
    if !permitted(&state, &user.uid, Level::Stored).await? {
        log(
            &state,
            &user.uid,
            host,
            Level::Stored,
            "refused",
            None,
            Some("not allowed".into()),
        )
        .await?;
        return Err(AppError::Api(
            ErrorCode::ServerSessionsOff,
            "the server does not keep credentials for this account",
        ));
    }
    let key = the_key(&state)?;
    if b.key != key.fingerprint {
        return Err(AppError::Api(
            ErrorCode::SessionsKeyChanged,
            "the bundle is sealed to a key this server does not have",
        ));
    }
    if (b.created - now()).abs() > ss::BUNDLE_MAX_SKEW_SECS {
        return Err(AppError::bad_request(
            "the bundle is too old or from the future: check this device's clock",
        ));
    }
    let target = key.open(b).map_err(|_| {
        AppError::bad_request("the bundle could not be opened (changed, or not for this server)")
    })?;
    if target.address.trim().is_empty() || target.port == 0 {
        return Err(AppError::bad_request("the bundle names no host"));
    }
    if hops(&target) > super::connect::MAX_HOPS {
        return Err(AppError::bad_request("too many jump hosts"));
    }
    let where_ = place(&target);
    let (protocol, address, port) = (target.protocol, target.address.clone(), target.port);
    drop(target);
    let json = serde_json::to_string(b).map_err(AppError::internal)?;
    let (uid, fp, metrics) = (user.uid.clone(), key.fingerprint.clone(), req.metrics);
    // Absent from an older app: the list the server has stays.
    let ignore = ignore_json(req.ignore_mounts.as_deref())?;
    let extras = Cols::of(&req.monitor)?;
    let ended = state
        .db
        .call(move |c| {
            let now = now();
            c.execute(
                "INSERT INTO stored_credentials (user_id, host, bundle, key_fp, protocol,
                 address, port, metrics, ignore_mounts, created, updated,
                 containers, main_mount, watch_paths, status_secs, job_alerts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?10, ?9, ?9, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT (user_id, host) DO UPDATE SET bundle = excluded.bundle,
                 key_fp = excluded.key_fp, protocol = excluded.protocol,
                 address = excluded.address, port = excluded.port,
                 metrics = excluded.metrics, updated = excluded.updated,
                 ignore_mounts = COALESCE(excluded.ignore_mounts, ignore_mounts),
                 containers = COALESCE(excluded.containers, containers),
                 main_mount = COALESCE(excluded.main_mount, main_mount),
                 watch_paths = COALESCE(excluded.watch_paths, watch_paths),
                 status_secs = COALESCE(excluded.status_secs, status_secs),
                 job_alerts = COALESCE(excluded.job_alerts, job_alerts)",
                params![
                    uid,
                    host.to_string(),
                    json,
                    fp,
                    protocol_name(protocol),
                    address,
                    port,
                    metrics,
                    now,
                    ignore,
                    extras.containers,
                    extras.main_mount,
                    extras.watch_paths,
                    extras.status_secs,
                    extras.job_alerts
                ],
            )?;
            // Metrics off: the server stops checking the host, so an alert
            // it raised ends now (#127).
            if metrics {
                Ok(false)
            } else {
                crate::notify::host_state(c, &uid, host, None)
            }
        })
        .await?;
    if ended {
        crate::notify::wake(&state);
    }
    log(
        &state,
        &user.uid,
        host,
        Level::Stored,
        "stored",
        where_,
        None,
    )
    .await?;
    // Running tunnels pick up the new credential.
    state.tunnels.refresh(&state, &user.uid, host).await;
    tracing::info!("level 2 credential kept");
    Ok(Json(Empty {}))
}

/// `PUT /v1/server-sessions/stored/{host}/scope`: changes only the host's
/// metrics flag and ignore list, keeping the sealed credential as it is
/// (#127: "metrics off" must reach the server from any device). Nothing
/// happens, and it still succeeds, when the server keeps nothing for the
/// host: clients send it on every host save without knowing which hosts
/// the server keeps.
pub async fn put_scope(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
    ApiJson(req): ApiJson<ScopeRequest>,
) -> Result<Json<Empty>, AppError> {
    let host = host_id(&host)?;
    let ignore = ignore_json(req.ignore_mounts.as_deref())?;
    let extras = Cols::of(&req.monitor)?;
    let (uid, metrics) = (user.uid.clone(), req.metrics);
    let ended = state
        .db
        .call(move |c| {
            let n = c.execute(
                "UPDATE stored_credentials SET metrics = COALESCE(?3, metrics),
                 ignore_mounts = COALESCE(?4, ignore_mounts), updated = ?5,
                 containers = COALESCE(?6, containers),
                 main_mount = COALESCE(?7, main_mount),
                 watch_paths = COALESCE(?8, watch_paths),
                 status_secs = COALESCE(?9, status_secs),
                 job_alerts = COALESCE(?10, job_alerts)
                 WHERE user_id = ?1 AND host = ?2",
                params![
                    uid,
                    host.to_string(),
                    metrics,
                    ignore,
                    now(),
                    extras.containers,
                    extras.main_mount,
                    extras.watch_paths,
                    extras.status_secs,
                    extras.job_alerts
                ],
            )?;
            if n == 0 {
                return Ok(false);
            }
            // Metrics off: the server stops checking the host, so an alert
            // it raised ends now.
            if metrics == Some(false) {
                crate::notify::host_state(c, &uid, host, None)
            } else {
                Ok(false)
            }
        })
        .await?;
    if ended {
        crate::notify::wake(&state);
    }
    Ok(Json(Empty {}))
}

/// `GET /v1/server-sessions/stored`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<StoredList>, AppError> {
    let uid = user.uid.clone();
    let credentials = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT host, protocol, address, port, metrics, created, updated
                 FROM stored_credentials WHERE user_id = ?1 ORDER BY created",
            )?;
            let rows = st.query_map([&uid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, u16>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (host, protocol, address, port, metrics, created, updated) = row?;
                out.push(Stored {
                    host: Uuid::parse_str(&host).map_err(AppError::internal)?,
                    protocol: protocol_of(&protocol),
                    address,
                    port,
                    metrics,
                    created,
                    updated,
                });
            }
            Ok(out)
        })
        .await?;
    Ok(Json(StoredList { credentials }))
}

/// `DELETE /v1/server-sessions/stored/{host}`: forgets the credential and
/// everything that uses it.
pub async fn delete(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let host = host_id(&host)?;
    let (uid, h) = (user.uid.clone(), host.to_string());
    let gone = state
        .db
        .call(move |c| {
            Ok(c.execute(
                "DELETE FROM stored_credentials WHERE user_id = ?1 AND host = ?2",
                params![uid, h],
            )?)
        })
        .await?;
    if gone == 0 {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    state.tunnels.stop_host(&user.uid, host);
    state.monitor.forget_host(&user.uid, host);
    log(
        &state,
        &user.uid,
        host,
        Level::Stored,
        "forgotten",
        None,
        Some("by the account".into()),
    )
    .await?;
    Ok(Json(Empty {}))
}

/// The kept credential of `host`, opened, for one use. Only while the
/// account may use level 2.
pub(crate) async fn open(state: &State, uid: &str, host: Uuid) -> Result<Target, AppError> {
    if !permitted(state, uid, Level::Stored).await? {
        return Err(AppError::Api(
            ErrorCode::ServerSessionsOff,
            "the server does not keep credentials for this account",
        ));
    }
    let key = the_key(state)?;
    let (u, h) = (uid.to_string(), host.to_string());
    let row: Option<(String, String)> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT bundle, key_fp FROM stored_credentials WHERE user_id = ?1 AND host = ?2",
                params![u, h],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
        .await?;
    let (json, fp) = row.ok_or(AppError::Api(
        ErrorCode::NotFound,
        "the server keeps no credential for that host",
    ))?;
    if fp != key.fingerprint {
        return Err(AppError::Api(
            ErrorCode::SessionsKeyChanged,
            "the kept credential is sealed to an earlier sessions key: start a session from \
             an app to keep it again",
        ));
    }
    let bundle: SealedBundle = serde_json::from_str(&json).map_err(AppError::internal)?;
    key.open(&bundle)
        .map_err(|_| AppError::internal("a kept credential could not be opened"))
}

use opnterm_proto::level2::{MAX_IGNORE_ENTRIES, MAX_IGNORE_LEN};

/// The ignore list as stored (`None` from an older app: the list stays),
/// or a 400 for a list that is too long.
fn ignore_json(list: Option<&[String]>) -> Result<Option<String>, AppError> {
    let Some(l) = list else { return Ok(None) };
    if l.len() > MAX_IGNORE_ENTRIES {
        return Err(AppError::bad_request(
            "the ignore list has more than 64 entries",
        ));
    }
    if l.iter().any(|e| e.len() > MAX_IGNORE_LEN) {
        return Err(AppError::bad_request(
            "an ignore list entry is longer than 4096 bytes",
        ));
    }
    serde_json::to_string(l)
        .map(Some)
        .map_err(AppError::internal)
}

/// Most watched paths one host may have, and the longest one.
const MAX_WATCH_PATHS: usize = 32;
const MAX_PATH_LEN: usize = 512;
/// The status check intervals the server runs (seconds); `0` is off.
pub(crate) const MIN_STATUS_SECS: u32 = 30;
pub(crate) const MAX_STATUS_SECS: u32 = 3600;

/// The Monitoring settings as stored: `None` leaves the column alone.
struct Cols {
    containers: Option<bool>,
    job_alerts: Option<bool>,
    main_mount: Option<String>,
    watch_paths: Option<String>,
    status_secs: Option<u32>,
}

impl Cols {
    fn of(m: &opnterm_proto::level2::MonitorExtras) -> Result<Cols, AppError> {
        let watch_paths = m
            .watch_paths
            .as_ref()
            .map(|l| {
                let clean: Vec<&String> = l
                    .iter()
                    .filter(|p| p.starts_with('/') && p.len() <= MAX_PATH_LEN)
                    .filter(|p| !p.chars().any(char::is_control))
                    .take(MAX_WATCH_PATHS)
                    .collect();
                serde_json::to_string(&clean).map_err(AppError::internal)
            })
            .transpose()?;
        Ok(Cols {
            containers: m.containers,
            job_alerts: m.job_alerts,
            main_mount: m
                .main_mount
                .as_ref()
                .map(|p| p.chars().take(MAX_PATH_LEN).collect()),
            watch_paths,
            // Anything but off is kept within the range the server runs.
            status_secs: m.status_check_secs.map(|s| {
                if s == 0 {
                    0
                } else {
                    s.clamp(MIN_STATUS_SECS, MAX_STATUS_SECS)
                }
            }),
        })
    }
}

/// A host whose credential the server keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    pub user: String,
    pub host: Uuid,
    pub protocol: Protocol,
    pub metrics: bool,
    /// Mounts and filesystem types its disk alerts skip.
    pub ignore_mounts: Vec<String>,
    /// Container alerts on.
    pub containers: bool,
    /// Scheduled job alerts on: the probe also looks for failed jobs.
    pub job_alerts: bool,
    /// The mount the DISK ring shows (only for the apps; alerts ignore it).
    pub main_mount: Option<String>,
    /// Extra paths the probe reports.
    pub watch_paths: Vec<String>,
    /// Seconds between status checks; `None`: off (the host is only
    /// checked for answering).
    pub status_secs: Option<u32>,
}

/// The status check interval of a host that never had one sent.
pub(crate) const DEFAULT_STATUS_SECS: u32 = 60;

impl Kept {
    /// Reads the stored Monitoring columns (`NULL` is "never sent").
    pub(crate) fn scope_from(
        ignore: Option<String>,
        containers: Option<bool>,
        main_mount: Option<String>,
        watch: Option<String>,
        status: Option<u32>,
    ) -> (Vec<String>, bool, Option<String>, Vec<String>, Option<u32>) {
        let list = |j: Option<String>| -> Vec<String> {
            j.and_then(|j| serde_json::from_str(&j).ok())
                .unwrap_or_default()
        };
        (
            list(ignore),
            containers.unwrap_or(true),
            main_mount.filter(|m| !m.is_empty()),
            list(watch),
            match status {
                None => Some(DEFAULT_STATUS_SECS),
                Some(0) => None,
                Some(s) => Some(s),
            },
        )
    }
}

/// Every host whose credential the server keeps.
pub(crate) async fn all(state: &State) -> Result<Vec<Kept>, AppError> {
    state
        .db
        .call(|c| {
            let mut st = c.prepare(
                "SELECT user_id, host, protocol, metrics, ignore_mounts, containers, main_mount,
                 watch_paths, status_secs, job_alerts FROM stored_credentials",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<bool>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<u32>>(8)?,
                    r.get::<_, Option<bool>>(9)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (user, h, p, metrics, ignore, containers, main_mount, watch, status, jobs) =
                    row?;
                let (ignore_mounts, containers, main_mount, watch_paths, status_secs) =
                    Kept::scope_from(ignore, containers, main_mount, watch, status);
                if let Ok(host) = Uuid::parse_str(&h) {
                    out.push(Kept {
                        user,
                        host,
                        protocol: protocol_of(&p),
                        metrics,
                        ignore_mounts,
                        containers,
                        job_alerts: jobs.unwrap_or(false),
                        main_mount,
                        watch_paths,
                        status_secs,
                    });
                }
            }
            Ok(out)
        })
        .await
}

/// Deletes everything an account keeps at level 2 (it lost the
/// permission or was disabled), and stops what uses it.
pub(crate) async fn forget_user(state: &State, uid: &str) -> Result<usize, AppError> {
    let u = uid.to_string();
    let gone = state
        .db
        .call(move |c| Ok(c.execute("DELETE FROM stored_credentials WHERE user_id = ?1", [&u])?))
        .await?;
    state.tunnels.stop_user(uid);
    state.monitor.forget_user(uid);
    if gone > 0 {
        tracing::info!("forgot {gone} kept credential(s) of an account");
    }
    Ok(gone)
}

/// Deletes everything kept at level 2, for every account (an admin turned
/// level 2 off).
pub(crate) async fn forget_all(state: &State) -> Result<usize, AppError> {
    let gone = state
        .db
        .call(|c| Ok(c.execute("DELETE FROM stored_credentials", [])?))
        .await?;
    state.tunnels.stop_all();
    state.monitor.forget_all();
    tracing::info!("level 2 turned off: forgot {gone} kept credential(s)");
    Ok(gone)
}

/// At start, with `OPNTERM_SESSIONS_KEY_PREVIOUS` set: seals what is kept
/// for the previous key again to the current one (credentials, snippet
/// bodies and run output). Returns how many rows changed.
pub(crate) async fn rotate(state: &State) -> Result<usize, AppError> {
    let (Some(key), Some(prev)) = (
        state.sessions_key.as_ref(),
        state.sessions_key_previous.as_ref(),
    ) else {
        return Ok(0);
    };
    if key.fingerprint == prev.fingerprint {
        return Ok(0);
    }
    let (old_fp, new_fp) = (prev.fingerprint.clone(), key.fingerprint.clone());
    // Each step reads, re-seals in memory and writes in one transaction.
    let st = state.clone();
    state
        .db
        .call(move |c| {
            let key = st.sessions_key.as_ref().expect("checked above");
            let prev = st.sessions_key_previous.as_ref().expect("checked above");
            let tx = c.transaction()?;
            let mut changed = 0;
            {
                let mut q = tx.prepare(
                    "SELECT user_id, host, bundle FROM stored_credentials WHERE key_fp = ?1",
                )?;
                let rows: Vec<(String, String, String)> = q
                    .query_map([&old_fp], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<_, _>>()?;
                for (u, h, json) in rows {
                    let Ok(b) = serde_json::from_str::<SealedBundle>(&json) else {
                        continue;
                    };
                    let Ok(target) = prev.open(&b) else { continue };
                    let Ok(nb) = key.reseal(&b, &target) else {
                        continue;
                    };
                    let nj = serde_json::to_string(&nb).map_err(AppError::internal)?;
                    changed += tx.execute(
                        "UPDATE stored_credentials SET bundle = ?3, key_fp = ?4
                         WHERE user_id = ?1 AND host = ?2",
                        params![u, h, nj, new_fp],
                    )?;
                }
            }
            changed += reseal_column(
                &tx,
                "scheduled_snippets",
                "body",
                "snippet",
                (prev, key),
                (&old_fp, &new_fp),
            )?;
            changed += reseal_column(
                &tx,
                "account_unlocks",
                "part",
                crate::api::passkey::ACCOUNT_UNLOCK_CONTEXT,
                (prev, key),
                (&old_fp, &new_fp),
            )?;
            changed += reseal_column(
                &tx,
                "snippet_runs",
                "output",
                "run",
                (prev, key),
                (&old_fp, &new_fp),
            )?;
            tx.commit()?;
            Ok(changed)
        })
        .await
}

/// Re-encrypts one encrypted column for the new key.
fn reseal_column(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    column: &str,
    context: &str,
    (prev, key): (&SessionsKey, &SessionsKey),
    (old_fp, new_fp): (&str, &str),
) -> Result<usize, AppError> {
    let mut q = tx.prepare(&format!(
        "SELECT id, {column} FROM {table} WHERE key_fp = ?1"
    ))?;
    let rows: Vec<(String, Vec<u8>)> = q
        .query_map([old_fp], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (id, sealed) in rows {
        let ctx = format!("{context}:{id}");
        let Some(plain) = prev.open_data(&ctx, &sealed) else {
            continue;
        };
        let new = key.seal_data(&ctx, &plain);
        changed += tx.execute(
            &format!("UPDATE {table} SET {column} = ?2, key_fp = ?3 WHERE id = ?1"),
            params![id, new, new_fp],
        )?;
    }
    Ok(changed)
}
