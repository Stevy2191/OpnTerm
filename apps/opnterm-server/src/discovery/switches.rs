// SPDX-License-Identifier: AGPL-3.0-or-later
//! The topology: managed switches the server polls over SNMP for their
//! LLDP and CDP neighbours and their forwarding tables
//! (`opnterm_scan::topology`), and what that says about where each
//! inventory device is plugged in.
//!
//! - Every account adds its own switches, and sees only the map of those.
//! - The community or the SNMPv3 passwords are sealed with the server's
//!   switch key (from `OPNTERM_SECRET_KEY`), opened only in memory to
//!   poll, never sent back, never logged; a backup holds them sealed.
//! - A switch is polled when it is saved, when its owner asks, and every
//!   [`POLL_EVERY_MINUTES`]; only where the relay's rules allow.

use super::access;
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::discovery::{
    Link, PortDevice, SNMP_PORT, SnmpVersion, Switch, SwitchList, SwitchRequest, Topology,
    TopologyNeighbour, TopologyPort, TopologySwitch,
};
use opnterm_proto::{Empty, ErrorCode};
use opnterm_scan::snmp::usm::{AuthProto, MIN_PASSWORD, PrivProto};
use opnterm_scan::snmp::{Client, Security};
use opnterm_scan::topology::{self, Kind, Learned, Neighbour, Port, Protocol};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

/// How often each switch is polled.
pub const POLL_EVERY_MINUTES: i64 = 15;
/// The most switches a server keeps.
const MAX_SWITCHES: i64 = 200;
/// One SNMP request's wait (it is sent three times).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// A whole poll's.
const POLL_TIMEOUT: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_secs(60);

/// A switch's secrets, sealed at rest.
#[derive(Default, Serialize, Deserialize)]
struct Secret {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    community: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    privacy_password: Option<String>,
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.community.zeroize();
        self.auth_password.zeroize();
        self.privacy_password.zeroize();
    }
}

fn seal(state: &State, id: &str, s: &Secret) -> Vec<u8> {
    let json = Zeroizing::new(serde_json::to_vec(s).expect("a secret serializes"));
    crate::totp::seal(&state.keys.switch_seal, id, &json)
}

fn unseal(key: &[u8; 32], id: &str, sealed: &[u8]) -> Result<Secret, AppError> {
    let plain = crate::totp::unseal(key, id, sealed)
        // Another OPNTERM_SECRET_KEY, or a changed row.
        .map_err(|_| AppError::internal("cannot unseal a switch's SNMP secret"))?;
    serde_json::from_slice(&plain).map_err(|_| AppError::internal("a switch's secret is malformed"))
}

/// What a poll learned, as kept.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    sys_name: Option<String>,
    #[serde(default)]
    sys_descr: Option<String>,
    ports: Vec<StoredPort>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredPort {
    index: u32,
    name: String,
    neighbours: Vec<StoredNeighbour>,
    macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredNeighbour {
    protocol: String,
    name: Option<String>,
    port: Option<String>,
    address: Option<Ipv4Addr>,
    chassis_mac: Option<String>,
    description: Option<String>,
    kind: String,
}

fn kind_of(k: &str) -> Kind {
    [
        Kind::Switch,
        Kind::Router,
        Kind::AccessPoint,
        Kind::Phone,
        Kind::Host,
    ]
    .into_iter()
    .find(|x| x.key() == k)
    .unwrap_or(Kind::Other)
}

fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let v: Vec<u8> = s
        .split(':')
        .map(|h| u8::from_str_radix(h, 16).ok())
        .collect::<Option<_>>()?;
    v.try_into().ok()
}

impl Stored {
    fn from_learned(l: &Learned) -> Stored {
        Stored {
            sys_name: l.sys_name.clone(),
            sys_descr: l.sys_descr.clone(),
            ports: l
                .ports
                .iter()
                .map(|p| StoredPort {
                    index: p.index,
                    name: p.name.clone(),
                    neighbours: p
                        .neighbours
                        .iter()
                        .map(|n| StoredNeighbour {
                            protocol: n.protocol.label().into(),
                            name: n.name.clone(),
                            port: n.port.clone(),
                            address: n.address,
                            chassis_mac: n.chassis_mac.as_ref().map(topology::mac_text),
                            description: n.description.clone(),
                            kind: n.kind.key().into(),
                        })
                        .collect(),
                    macs: p.macs.iter().map(topology::mac_text).collect(),
                })
                .collect(),
        }
    }

    fn to_learned(&self) -> Learned {
        Learned {
            sys_name: self.sys_name.clone(),
            sys_descr: self.sys_descr.clone(),
            ports: self
                .ports
                .iter()
                .map(|p| Port {
                    index: p.index,
                    name: p.name.clone(),
                    neighbours: p
                        .neighbours
                        .iter()
                        .map(|n| Neighbour {
                            protocol: if n.protocol == "CDP" {
                                Protocol::Cdp
                            } else {
                                Protocol::Lldp
                            },
                            name: n.name.clone(),
                            port: n.port.clone(),
                            address: n.address,
                            chassis_mac: n.chassis_mac.as_deref().and_then(parse_mac),
                            description: n.description.clone(),
                            kind: kind_of(&n.kind),
                        })
                        .collect(),
                    macs: p.macs.iter().filter_map(|m| parse_mac(m)).collect(),
                })
                .collect(),
        }
    }
}

/// A switch's row.
struct Row {
    switch: Switch,
    secret: Vec<u8>,
    result: Option<Stored>,
}

const SELECT: &str = "SELECT id, name, address, port, version, v3_user, auth, privacy, secret,
        last_poll, error, result FROM discovery_switches";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    let id: String = r.get(0)?;
    let version: String = r.get(4)?;
    let result: Option<String> = r.get(11)?;
    let result: Option<Stored> = result.and_then(|j| serde_json::from_str(&j).ok());
    Ok(Row {
        switch: Switch {
            id: Uuid::parse_str(&id).unwrap_or_default(),
            name: r.get(1)?,
            address: r.get(2)?,
            port: r.get(3)?,
            version: if version == "v3" {
                SnmpVersion::V3
            } else {
                SnmpVersion::V2c
            },
            v3_user: r.get(5)?,
            auth: r.get(6)?,
            privacy: r.get(7)?,
            last_poll_ms: r.get(9)?,
            error: r.get(10)?,
            sys_name: result.as_ref().and_then(|s| s.sys_name.clone()),
            sys_descr: result.as_ref().and_then(|s| s.sys_descr.clone()),
        },
        secret: r.get(8)?,
        result,
    })
}

/// The switches `uid` added.
fn all(c: &Connection, uid: &str) -> Result<Vec<Row>, AppError> {
    let mut st = c.prepare(&format!(
        "{SELECT} WHERE created_by = ?1 ORDER BY lower(name), id"
    ))?;
    let rows = st.query_map([uid], row)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn one(c: &Connection, id: &str) -> Result<Row, AppError> {
    c.query_row(&format!("{SELECT} WHERE id = ?1"), [id], row)
        .optional()?
        .ok_or(AppError::code(ErrorCode::NotFound))
}

/// [`one`], if `uid` added it.
fn own(c: &Connection, id: &str, uid: &str) -> Result<Row, AppError> {
    c.query_row(
        &format!("{SELECT} WHERE id = ?1 AND created_by = ?2"),
        [id, uid],
        row,
    )
    .optional()?
    .ok_or(AppError::code(ErrorCode::NotFound))
}

fn told(msg: impl Into<String>) -> AppError {
    AppError::Told(ErrorCode::BadRequest, msg.into())
}

/// A checked request: the fields to keep and the secrets (the saved ones
/// where a new one was not typed).
struct Checked {
    name: String,
    ip: IpAddr,
    port: u16,
    version: SnmpVersion,
    v3_user: Option<String>,
    auth: Option<AuthProto>,
    privacy: Option<PrivProto>,
    secret: Secret,
}

fn typed(s: &Option<String>) -> Option<String> {
    s.as_deref().filter(|s| !s.is_empty()).map(str::to_string)
}

fn check(state: &State, req: &SwitchRequest, saved: Option<Secret>) -> Result<Checked, AppError> {
    let name = req.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(told("Give the switch a name (at most 64 characters)."));
    }
    let ip: IpAddr = req
        .address
        .trim()
        .parse()
        .map_err(|_| told("Type the switch's IP address, such as 10.0.0.2."))?;
    if let Some(why) = state.relay.refuses(ip) {
        return Err(AppError::Told(
            ErrorCode::Forbidden,
            format!("The relay's rules do not allow {ip}: {why}"),
        ));
    }
    let port = req.port.unwrap_or(SNMP_PORT);
    if port == 0 {
        return Err(told(
            "The SNMP port is 1 to 65535 (161 unless the switch says otherwise).",
        ));
    }
    let saved = saved.unwrap_or_default();
    let mut secret = Secret::default();
    let (mut v3_user, mut auth, mut privacy) = (None, None, None);
    match req.version {
        SnmpVersion::V2c => {
            secret.community = typed(&req.community).or_else(|| saved.community.clone());
            match secret.community.as_deref() {
                None => return Err(told("Type the switch's SNMP community.")),
                Some(c) if c.len() > 255 => {
                    return Err(told("The community is at most 255 characters."));
                }
                _ => {}
            }
        }
        SnmpVersion::V3 => {
            let user = req.v3_user.as_deref().unwrap_or("").trim().to_string();
            if user.is_empty() || user.len() > 32 {
                return Err(told("Type the SNMPv3 user (at most 32 characters)."));
            }
            v3_user = Some(user);
            auth = match req.auth.as_deref().filter(|a| !a.is_empty()) {
                None => None,
                Some(a) => Some(AuthProto::from_key(a).ok_or_else(|| {
                    told("Authentication is SHA or SHA-256 (MD5 is not offered).")
                })?),
            };
            privacy = match req.privacy.as_deref().filter(|p| !p.is_empty()) {
                None => None,
                Some(p) => Some(
                    PrivProto::from_key(p)
                        .ok_or_else(|| told("Privacy is AES (DES is not offered)."))?,
                ),
            };
            if privacy.is_some() && auth.is_none() {
                return Err(told("Privacy needs authentication too."));
            }
            if auth.is_some() {
                secret.auth_password =
                    typed(&req.auth_password).or_else(|| saved.auth_password.clone());
                match secret.auth_password.as_deref() {
                    None => return Err(told("Type the authentication password.")),
                    Some(p) if p.len() < MIN_PASSWORD => {
                        return Err(told("SNMPv3 passwords are at least 8 characters."));
                    }
                    _ => {}
                }
            }
            if privacy.is_some() {
                secret.privacy_password =
                    typed(&req.privacy_password).or_else(|| saved.privacy_password.clone());
                match secret.privacy_password.as_deref() {
                    None => return Err(told("Type the privacy password.")),
                    Some(p) if p.len() < MIN_PASSWORD => {
                        return Err(told("SNMPv3 passwords are at least 8 characters."));
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(Checked {
        name,
        ip,
        port,
        version: req.version,
        v3_user,
        auth,
        privacy,
        secret,
    })
}

fn version_key(v: SnmpVersion) -> &'static str {
    match v {
        SnmpVersion::V2c => "v2c",
        SnmpVersion::V3 => "v3",
    }
}

/// `GET /v1/discovery/switches`: the account's own.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<SwitchList>, AppError> {
    access(&state, &user)?;
    let rows = state.db.call(move |c| all(c, &user.uid)).await?;
    Ok(Json(SwitchList {
        switches: rows.into_iter().map(|r| r.switch).collect(),
    }))
}

/// `POST /v1/discovery/switches`: saved, then polled.
pub async fn create(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<SwitchRequest>,
) -> Result<Json<Switch>, AppError> {
    access(&state, &user)?;
    let c = check(&state, &req, None)?;
    let id = Uuid::new_v4().to_string();
    let sealed = seal(&state, &id, &c.secret);
    let by = user.uid.clone();
    let now = super::scan::now_ms();
    let key = id.clone();
    let sw = state
        .db
        .call(move |db| {
            let n: i64 = db.query_row(
                "SELECT count(*) FROM discovery_switches WHERE created_by = ?1",
                [&by],
                |r| r.get(0),
            )?;
            if n >= MAX_SWITCHES {
                return Err(told(format!(
                    "You can add at most {MAX_SWITCHES} switches."
                )));
            }
            db.execute(
                "INSERT INTO discovery_switches (id, name, address, port, version, v3_user, auth,
                     privacy, secret, created, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    key,
                    c.name,
                    c.ip.to_string(),
                    c.port,
                    version_key(c.version),
                    c.v3_user,
                    c.auth.map(AuthProto::key),
                    c.privacy.map(PrivProto::key),
                    sealed,
                    now,
                    by,
                ],
            )?;
            Ok(one(db, &key)?.switch)
        })
        .await?;
    tracing::info!(switch = %id, "discovery: a switch added");
    spawn_poll(state, id);
    Ok(Json(sw))
}

/// `PUT /v1/discovery/switches/{id}`: a secret left empty keeps
/// the saved one.
pub async fn update(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    ApiJson(req): ApiJson<SwitchRequest>,
) -> Result<Json<Switch>, AppError> {
    access(&state, &user)?;
    let key = id.to_string();
    let k = key.clone();
    let uid = user.uid.clone();
    let old = state.db.call(move |db| own(db, &k, &uid)).await?;
    let saved = unseal(&state.keys.switch_seal, &key, &old.secret)?;
    let c = check(&state, &req, Some(saved))?;
    let sealed = seal(&state, &key, &c.secret);
    let k = key.clone();
    let sw = state
        .db
        .call(move |db| {
            db.execute(
                "UPDATE discovery_switches SET name = ?2, address = ?3, port = ?4, version = ?5,
                     v3_user = ?6, auth = ?7, privacy = ?8, secret = ?9, error = NULL
                 WHERE id = ?1",
                params![
                    k,
                    c.name,
                    c.ip.to_string(),
                    c.port,
                    version_key(c.version),
                    c.v3_user,
                    c.auth.map(AuthProto::key),
                    c.privacy.map(PrivProto::key),
                    sealed,
                ],
            )?;
            Ok(one(db, &k)?.switch)
        })
        .await?;
    spawn_poll(state, key);
    Ok(Json(sw))
}

/// `DELETE /v1/discovery/switches/{id}`.
pub async fn remove(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Empty>, AppError> {
    access(&state, &user)?;
    let key = id.to_string();
    let n = state
        .db
        .call(move |db| {
            Ok(db.execute(
                "DELETE FROM discovery_switches WHERE id = ?1 AND created_by = ?2",
                [key, user.uid],
            )?)
        })
        .await?;
    if n == 0 {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    Ok(Json(Empty {}))
}

/// `POST /v1/discovery/switches/{id}/poll`: polls now and
/// answers once it is done.
pub async fn poll_now(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Switch>, AppError> {
    access(&state, &user)?;
    let key = id.to_string();
    let k = key.clone();
    state.db.call(move |db| own(db, &k, &user.uid)).await?;
    poll(&state, &key).await?;
    let sw = state.db.call(move |db| Ok(one(db, &key)?.switch)).await?;
    Ok(Json(sw))
}

fn spawn_poll(state: State, id: String) {
    tokio::spawn(async move {
        if let Err(e) = poll(&state, &id).await {
            tracing::warn!(switch = %id, "discovery: polling a switch: {e}");
        }
    });
}

/// Polls switch `id` and keeps what it learned (or why it failed). One
/// poll of a switch at a time; a second waits for the first.
pub(crate) async fn poll(state: &State, id: &str) -> Result<(), AppError> {
    let lock = {
        let mut locks = state
            .discovery
            .polling
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        locks.entry(id.to_string()).or_default().clone()
    };
    let _held = lock.lock().await;
    let k = id.to_string();
    let r = state.db.call(move |db| one(db, &k)).await?;
    let ip: IpAddr = r
        .switch
        .address
        .parse()
        .map_err(|_| AppError::internal("a switch's address"))?;
    let outcome = if let Some(why) = state.relay.refuses(ip) {
        Err(format!("the relay's rules no longer allow {ip}: {why}"))
    } else {
        let secret = unseal(&state.keys.switch_seal, id, &r.secret)?;
        let security = security_of(&r.switch, &secret);
        drop(secret);
        let addr = SocketAddr::new(ip, r.switch.port);
        let walked = tokio::time::timeout(POLL_TIMEOUT, async move {
            let mut c = Client::connect(addr, security, REQUEST_TIMEOUT).await?;
            topology::poll(&mut c).await
        })
        .await;
        match walked {
            Ok(Ok(w)) => Ok(Stored::from_learned(&topology::parse(&w))),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("the poll took too long".to_string()),
        }
    };
    let now = super::scan::now_ms();
    let k = id.to_string();
    match outcome {
        Ok(stored) => {
            let json = serde_json::to_string(&stored).map_err(AppError::internal)?;
            state
                .db
                .call(move |db| {
                    db.execute(
                        "UPDATE discovery_switches SET last_poll = ?2, error = NULL, result = ?3
                         WHERE id = ?1",
                        params![k, now, json],
                    )?;
                    Ok(())
                })
                .await
        }
        Err(why) => {
            tracing::info!(switch = %id, "discovery: a switch did not answer: {why}");
            state
                .db
                .call(move |db| {
                    db.execute(
                        "UPDATE discovery_switches SET last_poll = ?2, error = ?3 WHERE id = ?1",
                        params![k, now, why],
                    )?;
                    Ok(())
                })
                .await
        }
    }
}

fn security_of(s: &Switch, secret: &Secret) -> Security {
    match s.version {
        SnmpVersion::V2c => Security::V2c {
            community: Zeroizing::new(secret.community.clone().unwrap_or_default()),
        },
        SnmpVersion::V3 => {
            let auth = s.auth.as_deref().and_then(AuthProto::from_key).map(|p| {
                (
                    p,
                    Zeroizing::new(secret.auth_password.clone().unwrap_or_default()),
                )
            });
            let privacy = s
                .privacy
                .as_deref()
                .and_then(PrivProto::from_key)
                .filter(|_| auth.is_some())
                .map(|p| {
                    (
                        p,
                        Zeroizing::new(secret.privacy_password.clone().unwrap_or_default()),
                    )
                });
            Security::V3 {
                user: s.v3_user.clone().unwrap_or_default(),
                auth,
                privacy,
            }
        }
    }
}

/// Every minute: polls the switches not polled for
/// [`POLL_EVERY_MINUTES`], while Network discovery is on.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(e) = poll_due(&state).await {
                tracing::warn!("discovery: polling switches: {e}");
            }
        }
    });
}

async fn poll_due(state: &State) -> Result<(), AppError> {
    if !state.discovery.config.enabled {
        return Ok(());
    }
    let since = super::scan::now_ms() - POLL_EVERY_MINUTES * 60_000;
    let due: Vec<String> = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT id FROM discovery_switches WHERE last_poll IS NULL OR last_poll <= ?1",
            )?;
            let rows = st.query_map([since], |r| r.get(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    for id in due {
        if let Err(e) = poll(state, &id).await {
            tracing::warn!(switch = %id, "discovery: polling a switch: {e}");
        }
    }
    Ok(())
}

/// A name as compared: lower case, without its domain (`sw1.example.net`
/// is `sw1`), unless it is an address.
fn bare(n: &str) -> String {
    let n = n.trim().trim_end_matches('.').to_ascii_lowercase();
    if n.parse::<IpAddr>().is_ok() {
        return n;
    }
    n.split('.').next().unwrap_or("").to_string()
}

/// What an inventory device is called, where.
struct Known {
    name: Option<String>,
    ip: Option<String>,
    kind: Option<String>,
}

/// The devices of the inventory `a` sees, by MAC address.
fn known(c: &Connection, a: &super::Access) -> Result<HashMap<String, Known>, AppError> {
    let mut st = c.prepare(
        "SELECT d.record, d.detail FROM discovery_devices d
         JOIN discovery_networks n ON n.id = d.network
         WHERE n.owner = ?1",
    )?;
    let rows = st.query_map([&a.uid], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (rec, detail) = row?;
        let Ok(rec) = serde_json::from_str::<opnterm_discovery::inventory::RememberedDevice>(&rec)
        else {
            continue;
        };
        let Some(mac) = rec.mac.as_deref().map(str::to_ascii_lowercase) else {
            continue;
        };
        let detail: Option<opnterm_proto::discovery::Device> = serde_json::from_str(&detail).ok();
        out.insert(
            mac,
            Known {
                name: rec.user_name.clone().or_else(|| rec.name.clone()),
                ip: rec.ip().map(|i| i.to_string()),
                kind: rec.user_kind.clone().or_else(|| detail.map(|d| d.kind)),
            },
        );
    }
    Ok(out)
}

/// `GET /v1/discovery/topology`.
pub async fn topology(S(state): S<State>, user: AuthUser) -> Result<Json<Topology>, AppError> {
    let a = access(&state, &user)?;
    let (rows, known) = state
        .db
        .call(move |c| Ok((all(c, &a.uid)?, known(c, &a)?)))
        .await?;
    Ok(Json(build(&rows, &known)))
}

fn build(rows: &[Row], known: &HashMap<String, Known>) -> Topology {
    let learned: Vec<Learned> = rows
        .iter()
        .map(|r| {
            r.result
                .as_ref()
                .map(Stored::to_learned)
                .unwrap_or_default()
        })
        .collect();
    // Which polled switch a neighbour is: by name (without the domain),
    // else by address.
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut addresses: HashMap<String, usize> = HashMap::new();
    for (i, (r, l)) in rows.iter().zip(&learned).enumerate() {
        for n in [Some(&r.switch.name), l.sys_name.as_ref()]
            .into_iter()
            .flatten()
        {
            names.entry(bare(n)).or_insert(i);
        }
        addresses.insert(r.switch.address.clone(), i);
    }
    let which = |me: usize, n: &Neighbour| -> Option<usize> {
        let by_name = n.name.as_deref().and_then(|x| names.get(&bare(x)).copied());
        let by_addr = n
            .address
            .and_then(|a| addresses.get(&a.to_string()).copied());
        by_name.or(by_addr).filter(|t| *t != me)
    };
    let refs: Vec<&Learned> = learned.iter().collect();
    let placed = topology::placements(&refs, |s, p| {
        p.neighbours.iter().any(|n| which(s, n).is_some())
    });
    let mut on: HashMap<(usize, u32), Vec<[u8; 6]>> = HashMap::new();
    for p in placed {
        on.entry((p.switch, p.port)).or_default().push(p.mac);
    }

    let mut links: BTreeMap<(Uuid, Uuid, String), Link> = BTreeMap::new();
    let mut switches = Vec::new();
    for (i, (r, l)) in rows.iter().zip(&learned).enumerate() {
        let id = r.switch.id;
        let mut ports = Vec::new();
        for p in &l.ports {
            let mut neighbours = Vec::new();
            for n in &p.neighbours {
                let t = which(i, n);
                if let Some(t) = t {
                    let other = rows[t].switch.id;
                    // One link per pair of ports, whichever side told.
                    let (key, link) = if id < other {
                        (
                            (id, other, p.name.clone()),
                            Link {
                                a: id,
                                a_port: p.name.clone(),
                                b: other,
                                b_port: n.port.clone(),
                            },
                        )
                    } else {
                        let theirs = n.port.clone().unwrap_or_default();
                        (
                            (other, id, theirs.clone()),
                            Link {
                                a: other,
                                a_port: theirs,
                                b: id,
                                b_port: Some(p.name.clone()),
                            },
                        )
                    };
                    links.entry(key).or_insert(link);
                }
                neighbours.push(TopologyNeighbour {
                    protocol: n.protocol.label().into(),
                    name: n.name.clone(),
                    port: n.port.clone(),
                    address: n.address.map(|a| a.to_string()),
                    description: n.description.clone(),
                    kind: n.kind.key().into(),
                    switch: t.map(|t| rows[t].switch.id),
                });
            }
            let mut devices = Vec::new();
            for m in on.get(&(i, p.index)).map(Vec::as_slice).unwrap_or_default() {
                let mac = topology::mac_text(m);
                match known.get(&mac) {
                    Some(k) => devices.push(PortDevice {
                        mac,
                        name: k.name.clone(),
                        ip: k.ip.clone(),
                        kind: k.kind.clone(),
                    }),
                    // Their own switch: every address on it is theirs to see.
                    None => devices.push(PortDevice {
                        mac,
                        name: None,
                        ip: None,
                        kind: None,
                    }),
                }
            }
            if neighbours.is_empty() && devices.is_empty() {
                continue;
            }
            ports.push(TopologyPort {
                index: p.index,
                name: p.name.clone(),
                uplink: p.is_uplink() || p.neighbours.iter().any(|n| which(i, n).is_some()),
                neighbours,
                devices,
                hidden: 0,
            });
        }
        switches.push(TopologySwitch {
            id,
            name: l.sys_name.clone().unwrap_or_else(|| r.switch.name.clone()),
            address: r.switch.address.clone(),
            last_poll_ms: r.switch.last_poll_ms,
            error: r.switch.error.clone(),
            ports,
        });
    }
    // A link both sides told of is kept once: the other side's report
    // has the ports the other way round.
    let mut out: Vec<Link> = Vec::new();
    for l in links.into_values() {
        let dup = out.iter().any(|o| {
            o.a == l.a
                && o.b == l.b
                && (o.a_port == l.a_port || (l.b_port.is_some() && o.b_port == l.b_port))
        });
        if !dup {
            out.push(l);
        }
    }
    Topology {
        switches,
        links: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compare_without_their_domain() {
        assert_eq!(bare("SW-Access.example.net."), "sw-access");
        assert_eq!(bare("10.0.0.2"), "10.0.0.2");
    }

    #[test]
    fn stored_results_read_back() {
        let l = Learned {
            sys_name: Some("sw".into()),
            sys_descr: None,
            ports: vec![Port {
                index: 3,
                name: "ge-0/0/3".into(),
                neighbours: vec![Neighbour {
                    protocol: Protocol::Cdp,
                    name: Some("phone".into()),
                    port: Some("Port 1".into()),
                    address: Some(Ipv4Addr::new(10, 0, 0, 9)),
                    chassis_mac: Some([1, 2, 3, 4, 5, 6]),
                    description: None,
                    kind: Kind::Phone,
                }],
                macs: vec![[0xaa, 0xbb, 0xcc, 0, 0, 1]],
            }],
        };
        assert_eq!(Stored::from_learned(&l).to_learned(), l);
    }
}
