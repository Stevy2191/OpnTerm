// SPDX-License-Identifier: AGPL-3.0-or-later
//! The inventory: remembered networks and their devices, as the app keeps
//! them (`opnterm_discovery::inventory`), in the server's database. Each
//! device row holds the inventory's record and the details last seen (the
//! wire form the page shows, with its New, Changed or Gone status and what
//! was heard passively).

use super::Access;
use super::scan::network_of;
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_core::discovery_types::NetworkRow;
use opnterm_discovery::device_kind::{DeviceKind, clean_user_notes};
use opnterm_discovery::discovery::DiscoveredDevice;
use opnterm_discovery::inventory::{
    Inventory, NetworkMatch, RememberedDevice, SeenNetwork, clean_user_name, gone_row,
    match_network,
};
use opnterm_discovery::wire::{from_wire, status_to_wire, to_wire};
use opnterm_proto::discovery::{
    Device, DeviceEdit, DeviceStatus, Network, NetworkDevices, NetworkEdit, NetworkList,
};
use opnterm_proto::{Empty, ErrorCode};
use opnterm_scan::Network as Subnet;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::Ipv4Addr;

/// What a finished scan left in the inventory.
#[derive(Debug, Default)]
pub struct Remembered {
    /// One line per network ("3 new, 1 gone").
    pub summary: Vec<String>,
    pub networks: Vec<i64>,
    pub gone: Vec<Device>,
    /// The scan's devices with their keys, networks and statuses.
    pub devices: Vec<Device>,
}

/// One network of a scan, as the server sees it.
struct Group {
    subnet: Subnet,
    gateway_mac: Option<String>,
    devices: Vec<DiscoveredDevice>,
    scanned: HashSet<Ipv4Addr>,
}

/// Splits a finished scan by network and names each network's gateway
/// (blocking: reads the routes and the neighbour table).
fn groups(devices: Vec<DiscoveredDevice>, scanned: Vec<Ipv4Addr>, typed: &[Subnet]) -> Vec<Group> {
    let ifaces = opnterm_scan::interfaces();
    let own: Vec<Subnet> = ifaces.iter().map(|i| i.network).collect();
    let mut by: BTreeMap<(u32, u8), Group> = BTreeMap::new();
    fn group(by: &mut BTreeMap<(u32, u8), Group>, n: Subnet) -> &mut Group {
        by.entry((u32::from(n.base()), n.prefix()))
            .or_insert_with(|| Group {
                subnet: n,
                gateway_mac: None,
                devices: Vec::new(),
                scanned: HashSet::new(),
            })
    }
    for ip in scanned {
        group(&mut by, network_of(ip, &own, typed))
            .scanned
            .insert(ip);
    }
    for d in devices {
        group(&mut by, network_of(d.ip(), &own, typed))
            .devices
            .push(d);
    }
    let gateways = opnterm_scan::netinfo::gateways();
    let table = opnterm_scan::neigh::read_table();
    let mut out: Vec<Group> = by.into_values().collect();
    for g in &mut out {
        if own.contains(&g.subnet) {
            g.gateway_mac = opnterm_scan::netinfo::identify(g.subnet, &ifaces, &gateways, &table)
                .and_then(|id| id.gateway_mac)
                .map(|m| m.to_string().to_ascii_lowercase());
        }
    }
    out
}

/// The networks `a` may match a scan against: everyone's with Shared
/// inventory on, else their own.
fn rows_for(c: &Connection, a: &Access) -> Result<Vec<NetworkRow>, AppError> {
    let mut st = c.prepare(
        "SELECT id, subnet, gateway_mac, wifi, name, first_seen, last_seen FROM discovery_networks
         WHERE ?1 OR owner = ?2",
    )?;
    let rows = st.query_map(params![a.shared, a.uid], |r| {
        Ok(NetworkRow {
            id: r.get(0)?,
            subnet: r.get(1)?,
            gateway_mac: r.get(2)?,
            wifi: r.get(3)?,
            name: r.get(4)?,
            first_seen: r.get(5)?,
            last_seen: r.get(6)?,
            devices: 0,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

type Rows = Vec<(String, RememberedDevice, Option<Device>)>;

fn device_rows(c: &Connection, network: i64) -> Result<Rows, AppError> {
    let mut st =
        c.prepare("SELECT key, record, detail FROM discovery_devices WHERE network = ?1")?;
    let rows = st.query_map([network], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (k, rec, detail) = row?;
        // A record another version wrote and this one can't read is left
        // out (and kept in the database).
        if let Ok(rec) = serde_json::from_str(&rec) {
            out.push((k, rec, serde_json::from_str(&detail).ok()));
        }
    }
    Ok(out)
}

fn save_device(
    c: &Connection,
    network: i64,
    key: &str,
    rec: &RememberedDevice,
    detail: &Device,
) -> Result<(), AppError> {
    c.execute(
        "INSERT INTO discovery_devices (network, key, record, detail) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(network, key) DO UPDATE SET record = excluded.record,
             detail = excluded.detail",
        params![
            network,
            key,
            serde_json::to_string(rec).map_err(AppError::internal)?,
            serde_json::to_string(detail).map_err(AppError::internal)?
        ],
    )?;
    Ok(())
}

/// What was heard passively stays with a device across scans.
fn keep_heard(w: &mut Device, old: Option<&Device>) {
    if let Some(old) = old {
        w.heard = old.heard.clone();
        w.dhcp_hostname = old.dhcp_hostname.clone();
        w.dhcp_vendor = old.dhcp_vendor.clone();
    }
}

/// How the scan went on one network.
enum Outcome {
    Saved {
        network: i64,
        summary: String,
        devices: Vec<Device>,
        gone: Vec<Device>,
    },
    /// No device found and the network is not remembered: nothing to keep.
    Empty,
    /// Several remembered networks could be it.
    Unsure,
}

fn remember_one(
    c: &Connection,
    a: &Access,
    g: &Group,
    probed: &[u16],
    now: i64,
) -> Result<Outcome, AppError> {
    let subnet = g.subnet.to_string();
    let seen = SeenNetwork {
        subnet: &subnet,
        gateway_mac: g.gateway_mac.as_deref(),
        wifi: None,
    };
    let id = match match_network(&rows_for(c, a)?, &seen) {
        NetworkMatch::Known(id) => id,
        NetworkMatch::New if g.devices.is_empty() => return Ok(Outcome::Empty),
        NetworkMatch::New => {
            c.execute(
                "INSERT INTO discovery_networks (owner, subnet, gateway_mac, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![a.uid, subnet, g.gateway_mac, now],
            )?;
            c.last_insert_rowid()
        }
        NetworkMatch::Unsure => return Ok(Outcome::Unsure),
    };
    let rows = device_rows(c, id)?;
    let details: HashMap<String, Device> = rows
        .iter()
        .filter_map(|(k, _, d)| d.clone().map(|d| (k.clone(), d)))
        .collect();
    let mut inventory = Inventory::from_rows(rows.into_iter().map(|(k, r, _)| (k, r)).collect());
    let report = inventory.apply_scan(&g.devices, |ip| g.scanned.contains(&ip), probed, now);
    let mut devices = Vec::new();
    for ((d, key), status) in g.devices.iter().zip(&report.write).zip(&report.statuses) {
        let Some(rec) = inventory.get(key) else {
            continue;
        };
        let mut d = d.clone();
        d.apply_override(Some(&rec.user()));
        d.first_seen = rec.first_seen;
        let mut w = to_wire(&d);
        w.key = Some(key.clone());
        w.network = Some(id);
        w.status = status_to_wire(status);
        keep_heard(&mut w, details.get(key));
        save_device(c, id, key, rec, &w)?;
        devices.push(w);
    }
    for k in &report.removed {
        c.execute(
            "DELETE FROM discovery_devices WHERE network = ?1 AND key = ?2",
            params![id, k],
        )?;
    }
    let mut gone = Vec::new();
    for g in &report.gone {
        let (Some(rec), Some(ip)) = (inventory.get(&g.key), g.ip) else {
            continue;
        };
        let mut w = match details.get(&g.key) {
            Some(old) => old.clone(),
            None => {
                let mut d = gone_row(rec, ip);
                d.apply_override(Some(&rec.user()));
                to_wire(&d)
            }
        };
        w.key = Some(g.key.clone());
        w.network = Some(id);
        w.answering = false;
        w.status = DeviceStatus::Gone;
        save_device(c, id, &g.key, rec, &w)?;
        gone.push(w);
    }
    c.execute(
        "UPDATE discovery_networks SET last_seen = ?2,
             gateway_mac = COALESCE(gateway_mac, ?3)
         WHERE id = ?1",
        params![id, now, g.gateway_mac],
    )?;
    Ok(Outcome::Saved {
        network: id,
        summary: report.summary.text(),
        devices,
        gone,
    })
}

/// Saves a finished scan to the inventory of each network it covered.
pub(crate) async fn remember_scan(
    state: &State,
    a: &Access,
    devices: Vec<DiscoveredDevice>,
    scanned: Vec<Ipv4Addr>,
    typed: Vec<Subnet>,
    probed: Vec<u16>,
) -> Result<Remembered, AppError> {
    let groups = tokio::task::spawn_blocking(move || groups(devices, scanned, &typed))
        .await
        .map_err(AppError::internal)?;
    let a = a.clone();
    let now = super::scan::now_ms();
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let mut out = Remembered::default();
            let several = groups.len() > 1;
            let line = |subnet: &Subnet, text: &str| {
                if several {
                    format!("{subnet}: {text}")
                } else {
                    text.to_string()
                }
            };
            for g in &groups {
                match remember_one(&tx, &a, g, &probed, now)? {
                    Outcome::Saved {
                        network,
                        summary,
                        devices,
                        gone,
                    } => {
                        out.summary.push(line(&g.subnet, &summary));
                        out.networks.push(network);
                        out.devices.extend(devices);
                        out.gone.extend(gone);
                    }
                    Outcome::Empty => {
                        if !several {
                            out.summary.push("No devices found".into());
                        }
                    }
                    Outcome::Unsure => out.summary.push(line(
                        &g.subnet,
                        "Another remembered network has the same addresses, and its router \
                         could not be identified this time, so this scan was not remembered.",
                    )),
                }
            }
            tx.commit()?;
            Ok(out)
        })
        .await
}

// --- The API ---------------------------------------------------------------

fn network_row(r: &rusqlite::Row, a: &Access) -> rusqlite::Result<Network> {
    let owner: String = r.get(7)?;
    let email: String = r.get(8)?;
    Ok(Network {
        id: r.get(0)?,
        subnet: r.get(1)?,
        gateway_mac: r.get(2)?,
        name: r.get(4)?,
        first_seen_ms: r.get(5)?,
        last_seen_ms: r.get(6)?,
        devices: r.get(9)?,
        email: (owner != a.uid).then_some(email),
        mine: owner == a.uid,
    })
}

const NETWORK_SELECT: &str = "SELECT n.id, n.subnet, n.gateway_mac, n.wifi, n.name, n.first_seen,
        n.last_seen, n.owner, u.email,
        (SELECT COUNT(*) FROM discovery_devices d WHERE d.network = n.id)
     FROM discovery_networks n JOIN users u ON u.id = n.owner";

/// The network `id`, if `a` sees it.
fn network(c: &Connection, a: &Access, id: i64) -> Result<Network, AppError> {
    let n = c
        .query_row(
            &format!("{NETWORK_SELECT} WHERE n.id = ?1 AND (?2 OR n.owner = ?3)"),
            params![id, a.is_admin || a.shared, a.uid],
            |r| network_row(r, a),
        )
        .optional()?;
    n.ok_or(AppError::code(ErrorCode::NotFound))
}

/// `GET /v1/discovery/networks`: newest first.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<NetworkList>, AppError> {
    let a = super::access(&state, &user).await?;
    let networks = state
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!(
                "{NETWORK_SELECT} WHERE ?1 OR n.owner = ?2 ORDER BY n.last_seen DESC, n.id"
            ))?;
            let rows = st.query_map(params![a.is_admin || a.shared, a.uid], |r| {
                network_row(r, &a)
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(NetworkList { networks }))
}

fn sort_devices(v: &mut [Device]) {
    v.sort_by_key(|d| {
        (
            d.addr
                .parse::<Ipv4Addr>()
                .map(u32::from)
                .unwrap_or(u32::MAX),
            d.key.clone(),
        )
    });
}

/// `GET /v1/discovery/networks/{id}`: the network and its devices.
pub async fn get(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<NetworkDevices>, AppError> {
    let a = super::access(&state, &user).await?;
    let out = state
        .db
        .call(move |c| {
            let network = network(c, &a, id)?;
            let mut devices: Vec<Device> = device_rows(c, id)?
                .into_iter()
                .filter_map(|(k, rec, d)| {
                    let mut d = d?;
                    d.key = Some(k);
                    d.network = Some(id);
                    d.user_name = rec.user_name.clone();
                    d.user_kind = rec.user_kind.clone();
                    d.user_notes = rec.notes.clone();
                    with_history(&mut d, &rec);
                    Some(d)
                })
                .collect();
            sort_devices(&mut devices);
            Ok(NetworkDevices { network, devices })
        })
        .await?;
    Ok(Json(out))
}

/// `PUT /v1/discovery/networks/{id}`: its name.
pub async fn rename(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<i64>,
    ApiJson(req): ApiJson<NetworkEdit>,
) -> Result<Json<Network>, AppError> {
    let a = super::access(&state, &user).await?;
    let name = req.name.as_deref().and_then(clean_user_name);
    let n = state
        .db
        .call(move |c| {
            network(c, &a, id)?;
            c.execute(
                "UPDATE discovery_networks SET name = ?2 WHERE id = ?1",
                params![id, name],
            )?;
            network(c, &a, id)
        })
        .await?;
    Ok(Json(n))
}

/// `DELETE /v1/discovery/networks/{id}`: forgets it and its devices.
pub async fn forget(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<Empty>, AppError> {
    let a = super::access(&state, &user).await?;
    state
        .db
        .call(move |c| {
            network(c, &a, id)?;
            c.execute("DELETE FROM discovery_networks WHERE id = ?1", [id])?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// Adds what the inventory remembers of the device's past: its
/// addresses (when more than one), its other names and the types it was
/// guessed to be (when more than one), newest first. Not kept in the
/// details row, which the record already holds this for.
fn with_history(d: &mut Device, rec: &RememberedDevice) {
    d.addresses = if rec.ips.len() > 1 {
        rec.ips.iter().rev().map(|s| s.ip.to_string()).collect()
    } else {
        Vec::new()
    };
    d.other_names = rec
        .names
        .iter()
        .rev()
        .filter(|n| Some(n.as_str()) != rec.name.as_deref())
        .cloned()
        .collect();
    d.kinds_seen = if rec.kinds.len() > 1 {
        rec.kinds.iter().rev().cloned().collect()
    } else {
        Vec::new()
    };
}

/// The device's details with the user's name, type and notes (its type
/// shown again from them).
fn with_user(d: &Device, rec: &RememberedDevice) -> Device {
    let mut w = match from_wire(d) {
        Some(mut dd) => {
            dd.apply_override(Some(&rec.user()));
            let mut w = to_wire(&dd);
            w.key = d.key.clone();
            w.network = d.network;
            w.status = d.status.clone();
            keep_heard(&mut w, Some(d));
            w
        }
        None => d.clone(),
    };
    w.user_name = rec.user_name.clone();
    w.user_kind = rec.user_kind.clone();
    w.user_notes = rec.notes.clone();
    w
}

/// `PUT /v1/discovery/networks/{id}/devices/{key}`: the user's name, type
/// and notes.
pub async fn edit_device(
    S(state): S<State>,
    user: AuthUser,
    Path((id, key)): Path<(i64, String)>,
    ApiJson(req): ApiJson<DeviceEdit>,
) -> Result<Json<Device>, AppError> {
    let a = super::access(&state, &user).await?;
    let kind = match req.kind.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        None => None,
        Some(k) => {
            Some(DeviceKind::from_key(k).ok_or(AppError::bad_request("unknown device type"))?)
        }
    };
    let name = req.name.as_deref().and_then(clean_user_name);
    let notes = req.notes.as_deref().and_then(clean_user_notes);
    let d = state
        .db
        .call(move |c| {
            network(c, &a, id)?;
            let (_, mut rec, detail) = device_rows(c, id)?
                .into_iter()
                .find(|(k, _, _)| *k == key)
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            rec.user_name = name;
            rec.user_kind = kind.map(|k| k.key().to_string());
            rec.notes = notes;
            let mut base = detail.unwrap_or_default();
            base.key = Some(key.clone());
            base.network = Some(id);
            let mut w = with_user(&base, &rec);
            save_device(c, id, &key, &rec, &w)?;
            with_history(&mut w, &rec);
            Ok(w)
        })
        .await?;
    Ok(Json(d))
}

/// `DELETE /v1/discovery/networks/{id}/devices/{key}`: forgets it.
pub async fn forget_device(
    S(state): S<State>,
    user: AuthUser,
    Path((id, key)): Path<(i64, String)>,
) -> Result<Json<Empty>, AppError> {
    let a = super::access(&state, &user).await?;
    state
        .db
        .call(move |c| {
            network(c, &a, id)?;
            let n = c.execute(
                "DELETE FROM discovery_devices WHERE network = ?1 AND key = ?2",
                params![id, key],
            )?;
            if n == 0 {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// `POST /v1/discovery/networks/{id}/devices/{key}/wake`: sends the
/// device a Wake-on-LAN packet from the server, on the subnet of the
/// server's own network that holds its address (a magic packet does not
/// cross routers). The relay's rules apply, as to a scan.
pub async fn wake_device(
    S(state): S<State>,
    user: AuthUser,
    Path((id, key)): Path<(i64, String)>,
) -> Result<Json<Empty>, AppError> {
    let a = super::access(&state, &user).await?;
    let rec = state
        .db
        .call(move |c| {
            network(c, &a, id)?;
            device_rows(c, id)?
                .into_iter()
                .find(|(k, _, _)| *k == key)
                .map(|(_, rec, _)| rec)
                .ok_or(AppError::code(ErrorCode::NotFound))
        })
        .await?;
    let mac: opnterm_scan::MacAddr =
        rec.mac
            .as_deref()
            .and_then(|m| m.parse().ok())
            .ok_or(AppError::bad_request(
                "this device's MAC address is not known, so it can't be woken",
            ))?;
    let ip = rec
        .ip()
        .ok_or(AppError::bad_request("this device has no address"))?;
    if state.relay.refuses(std::net::IpAddr::V4(ip)).is_some() {
        return Err(AppError::Api(
            ErrorCode::Forbidden,
            "this server's relay rules do not allow that address",
        ));
    }
    let broadcast = opnterm_scan::wol::broadcast_for(ip, &opnterm_scan::interfaces()).ok_or(
        AppError::bad_request(
            "the device is not on a network this server is attached to, and a wake-up \
             packet does not cross routers",
        ),
    )?;
    opnterm_scan::wol::wake(mac, broadcast).await.map_err(|e| {
        tracing::warn!("wake-on-LAN failed: {e}");
        AppError::bad_request("the server could not send the wake-up packet")
    })?;
    tracing::info!("wake-on-LAN sent for a device of network {id}");
    Ok(Json(Empty {}))
}

/// Devices heard passively: marks the remembered devices at these
/// addresses or MACs (on every network that holds the address) as heard,
/// with what was heard. Returns how many were changed.
pub(crate) fn mark_heard(
    c: &Connection,
    heard: &[super::passive::Sighting],
    now_ms: i64,
) -> Result<usize, AppError> {
    if heard.is_empty() {
        return Ok(0);
    }
    let tx = c.unchecked_transaction()?;
    let mut changed = 0;
    let nets: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, subnet FROM discovery_networks")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, subnet) in nets {
        let Some(net) = subnet
            .split_once('/')
            .and_then(|(a, p)| Subnet::new(a.parse().ok()?, p.parse().ok()?))
        else {
            continue;
        };
        let here: Vec<&super::passive::Sighting> = heard
            .iter()
            // A DHCP request may say no address: its MAC finds the device.
            .filter(|s| s.ip.is_none_or(|ip| net.contains(ip)))
            .collect();
        if here.is_empty() {
            continue;
        }
        for (k, rec, detail) in device_rows(&tx, id)? {
            let Some(mut d) = detail else { continue };
            let mut touched = false;
            for s in &here {
                let by_ip = s.ip.is_some_and(|ip| rec.ip() == Some(ip));
                let by_mac = s.mac.as_deref().is_some_and(|m| {
                    rec.mac
                        .as_deref()
                        .is_some_and(|r| r.eq_ignore_ascii_case(m))
                });
                if !(by_ip || by_mac) {
                    continue;
                }
                touched |= s.apply(&mut d);
            }
            if touched {
                d.last_seen_ms = d.last_seen_ms.max(now_ms);
                save_device(&tx, id, &k, &rec, &d)?;
                changed += 1;
            }
        }
    }
    tx.commit()?;
    Ok(changed)
}
