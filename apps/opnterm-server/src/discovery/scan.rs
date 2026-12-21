// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scans: started by a person or a schedule, run with the app's scanner,
//! followed by the page through an event cursor
//! (`GET /v1/discovery/scans/{id}?after=N`), and remembered in the
//! inventory when they finish. Kept in memory: a restart forgets running
//! and recent scans (the inventory and the log stay).

use super::{Access, MAX_RUNNING, access, store};
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use axum::Json;
use axum::extract::{Path, Query, State as S};
use opnterm_discovery::discovery::{
    DiscoveredDevice, all_ports_limit, from_scan, parse_scan_ports, parse_targets,
};
use opnterm_discovery::page::ranges_text;
use opnterm_discovery::wire::to_wire;
use opnterm_proto::discovery::{
    Device, ScanEvents, ScanInfo, ScanList, ScanRequest, ScanResult, ScanStarted, ScanState,
    SnmpRequest,
};
use opnterm_proto::{Empty, ErrorCode};
use opnterm_scan::{Community, Network, ScanEvent, ScanOptions};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// How long a finished scan can still be followed.
const KEEP_FINISHED_MS: i64 = 60 * 60 * 1000;
/// Finished scans kept per account.
const KEEP_PER_ACCOUNT: usize = 10;
/// An SNMP community string longer than this is refused.
const MAX_COMMUNITY: usize = 64;
/// How long asking over SNMP may take.
const ASK_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a scan has seen so far.
struct Progress {
    state: ScanState,
    ended_ms: Option<i64>,
    done: u32,
    total: u32,
    /// The event counter: each change to a device takes the next number.
    seq: u64,
    devices: HashMap<Ipv4Addr, (u64, DiscoveredDevice)>,
    /// What the inventory said about each, once remembered.
    remembered: HashMap<Ipv4Addr, Device>,
    result: Option<ScanResult>,
    /// Why it was stopped, when it was.
    stopped: Option<&'static str>,
    /// The addresses checked so far.
    checked: Vec<Ipv4Addr>,
    /// The scanner's last list, kept for asking the router afterwards.
    last: Option<Vec<opnterm_scan::Device>>,
}

/// One scan.
pub struct Scan {
    pub id: Uuid,
    pub owner: String,
    pub owner_is_admin: bool,
    pub email: String,
    pub targets: String,
    pub scheduled: bool,
    pub started_ms: i64,
    /// The server is on the network that was scanned.
    attached: bool,
    progress: Mutex<Progress>,
    /// Told when it is to stop.
    stopping: tokio::sync::Notify,
}

impl Scan {
    fn running(&self) -> bool {
        lock(&self.progress).state == ScanState::Running
    }

    fn info(&self, a: &Access) -> ScanInfo {
        let p = lock(&self.progress);
        ScanInfo {
            id: self.id,
            targets: self.targets.clone(),
            state: p.state,
            started_ms: self.started_ms,
            ended_ms: p.ended_ms,
            done: p.done,
            total: p.total,
            found: p.devices.values().filter(|(_, d)| d.answering).count() as u32,
            scheduled: self.scheduled,
            email: (self.owner != a.uid).then(|| self.email.clone()),
            mine: self.owner == a.uid,
            attached: self.attached,
        }
    }

    /// The device's state as the page sees it.
    fn wire(p: &Progress, ip: Ipv4Addr, d: &DiscoveredDevice) -> Device {
        p.remembered.get(&ip).cloned().unwrap_or_else(|| to_wire(d))
    }

    fn events(&self, a: &Access, after: u64) -> ScanEvents {
        let info = self.info(a);
        let p = lock(&self.progress);
        let mut changed: Vec<(&Ipv4Addr, &(u64, DiscoveredDevice))> =
            p.devices.iter().filter(|(_, (s, _))| *s > after).collect();
        changed.sort_by_key(|(ip, _)| **ip);
        ScanEvents {
            info,
            next: p.seq,
            devices: changed
                .into_iter()
                .map(|(ip, (_, d))| Self::wire(&p, *ip, d))
                .collect(),
            result: p.result.clone(),
            checked: ranges_text(&p.checked),
        }
    }

    fn update(&self, d: DiscoveredDevice) {
        let mut p = lock(&self.progress);
        p.seq += 1;
        let seq = p.seq;
        let ip = d.ip();
        match p.devices.get_mut(&ip) {
            Some((s, old)) => {
                *s = seq;
                old.merge(d, now_ms());
            }
            None => {
                let mut d = d;
                d.refresh_guess();
                p.devices.insert(ip, (seq, d));
            }
        }
    }

    /// Merges what asking said into the device, keeping what it was
    /// remembered as and when it was seen.
    fn learn(&self, d: DiscoveredDevice) {
        let mut p = lock(&self.progress);
        let ip = d.ip();
        let Some((_, old)) = p.devices.get_mut(&ip) else {
            return;
        };
        let (first, last) = (old.first_seen, old.last_seen);
        old.merge(d, last);
        old.first_seen = first;
        let merged = to_wire(old);
        p.seq += 1;
        let seq = p.seq;
        if let Some((s, _)) = p.devices.get_mut(&ip) {
            *s = seq;
        }
        if let Some(r) = p.remembered.get_mut(&ip) {
            // What the inventory knows stays; what was learned is added.
            *r = Device {
                key: r.key.take(),
                network: r.network,
                first_seen_ms: r.first_seen_ms,
                last_seen_ms: r.last_seen_ms,
                status: std::mem::take(&mut r.status),
                user_name: r.user_name.take(),
                user_kind: r.user_kind.take(),
                user_notes: r.user_notes.take(),
                heard: std::mem::take(&mut r.heard),
                addresses: std::mem::take(&mut r.addresses),
                other_names: std::mem::take(&mut r.other_names),
                kinds_seen: std::mem::take(&mut r.kinds_seen),
                ..merged
            };
        }
    }

    /// Stops it (it ends as Stopped). False when it was not running.
    fn stop(&self, why: &'static str) -> bool {
        let mut p = lock(&self.progress);
        if p.state != ScanState::Running {
            return false;
        }
        if p.stopped.is_none() {
            p.stopped = Some(why);
            // Kept until the runner waits for it, if it is not waiting yet.
            self.stopping.notify_one();
        }
        true
    }
}

/// The scans running and recently finished.
#[derive(Default)]
pub struct Scans {
    map: Mutex<HashMap<Uuid, Arc<Scan>>>,
}

impl Scans {
    fn visible(&self, a: &Access) -> Vec<Arc<Scan>> {
        let mut v: Vec<Arc<Scan>> = lock(&self.map)
            .values()
            .filter(|s| a.sees(&s.owner))
            .cloned()
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.started_ms));
        v
    }

    /// The running scans `a` can see.
    pub fn running_for(&self, a: &Access) -> Vec<ScanInfo> {
        self.visible(a)
            .iter()
            .filter(|s| s.running())
            .map(|s| s.info(a))
            .collect()
    }

    fn get(&self, id: Uuid, a: &Access) -> Option<Arc<Scan>> {
        lock(&self.map)
            .get(&id)
            .filter(|s| a.sees(&s.owner))
            .cloned()
    }

    /// Stops the running scans `f` picks.
    pub fn stop_where(&self, f: impl Fn(&Scan) -> bool, why: &'static str) -> usize {
        let all: Vec<Arc<Scan>> = lock(&self.map).values().cloned().collect();
        all.iter().filter(|s| f(s) && s.stop(why)).count()
    }

    /// Adds `scan` unless its account already runs one or the server runs
    /// [`MAX_RUNNING`]; forgets old finished scans.
    fn add(&self, scan: Arc<Scan>) -> Result<(), &'static str> {
        let mut m = lock(&self.map);
        let now = now_ms();
        m.retain(|_, s| {
            let p = lock(&s.progress);
            p.ended_ms.is_none_or(|e| now - e < KEEP_FINISHED_MS)
        });
        let mut mine: Vec<(i64, Uuid)> = m
            .values()
            .filter(|s| s.owner == scan.owner && !s.running())
            .map(|s| (s.started_ms, s.id))
            .collect();
        if mine.len() >= KEEP_PER_ACCOUNT {
            mine.sort();
            for (_, id) in &mine[..=mine.len() - KEEP_PER_ACCOUNT] {
                m.remove(id);
            }
        }
        let running: Vec<&Arc<Scan>> = m.values().filter(|s| s.running()).collect();
        if running.iter().any(|s| s.owner == scan.owner) {
            return Err("a scan of yours is already running: stop it or wait for it to finish");
        }
        if running.len() >= MAX_RUNNING {
            return Err(
                "the server is running as many scans as it allows: try again in a few minutes",
            );
        }
        m.insert(scan.id, scan);
        Ok(())
    }
}

impl Scans {
    /// Sets a finished scan running again, under the same limits as a new
    /// one: its account runs no other, and the server not too many.
    fn resume(&self, scan: &Arc<Scan>) -> Result<(), &'static str> {
        let m = lock(&self.map);
        let running: Vec<&Arc<Scan>> = m.values().filter(|s| s.running()).collect();
        if running.iter().any(|s| s.owner == scan.owner) {
            return Err("a scan of yours is already running: stop it or wait for it to finish");
        }
        if running.len() >= MAX_RUNNING {
            return Err(
                "the server is running as many scans as it allows: try again in a few minutes",
            );
        }
        let mut p = lock(&scan.progress);
        if p.state != ScanState::Finished || p.last.is_none() {
            return Err("this scan is not finished, or is no longer kept: scan again");
        }
        p.state = ScanState::Running;
        p.ended_ms = None;
        p.stopped = None;
        Ok(())
    }
}

/// The networks typed as subnets (`192.168.1.0/24`) in a scan's targets.
fn typed_networks(targets: &str) -> Vec<Network> {
    targets
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter_map(|e| {
            let (a, p) = e.trim().split_once('/')?;
            Network::new(a.parse().ok()?, p.parse().ok()?)
        })
        .collect()
}

/// The network a scanned address is remembered in: the server's own
/// network that holds it (the narrowest), else the narrowest subnet typed
/// that holds it, else its /24.
pub(crate) fn network_of(ip: Ipv4Addr, own: &[Network], typed: &[Network]) -> Network {
    let best = |list: &[Network]| {
        list.iter()
            .filter(|n| n.contains(ip) && n.prefix() >= 16)
            .max_by_key(|n| n.prefix())
            .copied()
    };
    best(own)
        .or_else(|| best(typed))
        .unwrap_or_else(|| Network::new(ip, 24).expect("24 is a valid prefix"))
}

/// What a scan will cover, after the relay's rules.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub addresses: Vec<Ipv4Addr>,
    pub ports: Vec<u16>,
    /// The ports every address is looked at on first; the same as `ports`
    /// for the user's own list.
    pub find_ports: Vec<u16>,
    /// The ports are the user's own list, tried on every address.
    pub own_list: bool,
    pub left_out: u32,
}

/// The scan's options for a plan; the user's own ports wait as long for a
/// connection as they always did.
fn options(p: &Plan, snmp: Option<Community>, routers: Option<Vec<Ipv4Addr>>) -> ScanOptions {
    let mut o = ScanOptions {
        ports: p.ports.clone(),
        find_ports: p.find_ports.clone(),
        snmp,
        routers,
        ..Default::default()
    };
    if p.own_list {
        o.find_timeout = o.connect_timeout;
    }
    o
}

/// Checks a scan request: the addresses and ports, the size limit, and
/// what the relay may reach.
pub(crate) fn plan(
    req: &ScanRequest,
    max: u32,
    refuses: impl Fn(Ipv4Addr) -> bool,
    port_allowed: impl Fn(u16) -> bool,
) -> Result<Plan, AppError> {
    let all = parse_targets(&req.targets).map_err(|e| AppError::Told(ErrorCode::BadRequest, e))?;
    if all.len() > max as usize {
        return Err(AppError::Told(
            ErrorCode::BadRequest,
            format!(
                "That is {} addresses. This server scans at most {max} at a time.",
                all.len()
            ),
        ));
    }
    let ports = match req
        .ports
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        None => opnterm_scan::USEFUL_PORTS.to_vec(),
        Some(p) => parse_scan_ports(p).map_err(|e| AppError::Told(ErrorCode::BadRequest, e))?,
    };
    // The default list is looked at in two steps; the user's own list is
    // the only one tried, on every address.
    let default_list = ports == opnterm_scan::USEFUL_PORTS;
    // More than 1024 ports is an All ports scan: it covers a few addresses
    // only, whatever the client checked.
    all_ports_limit(all.len(), &ports).map_err(|e| AppError::Told(ErrorCode::BadRequest, e))?;
    let ports: Vec<u16> = ports.into_iter().filter(|p| port_allowed(*p)).collect();
    // The relay's rules hold for the first look too. With none of the usual
    // first-look ports allowed, the first look uses the allowed ports.
    let find_ports: Vec<u16> = if default_list {
        let usual: Vec<u16> = opnterm_scan::FIND_PORTS
            .iter()
            .copied()
            .filter(|p| port_allowed(*p))
            .collect();
        if usual.is_empty() {
            ports.clone()
        } else {
            usual
        }
    } else {
        ports.clone()
    };
    if ports.is_empty() {
        return Err(AppError::Api(
            ErrorCode::RelayRefused,
            "the server's admin does not allow connections to any of these ports",
        ));
    }
    let total = all.len();
    let addresses: Vec<Ipv4Addr> = all.into_iter().filter(|a| !refuses(*a)).collect();
    if addresses.is_empty() {
        return Err(AppError::Api(
            ErrorCode::RelayRefused,
            "the server may not reach any of these addresses (its relay rules)",
        ));
    }
    Ok(Plan {
        left_out: (total - addresses.len()) as u32,
        addresses,
        ports,
        find_ports,
        own_list: !default_list,
    })
}

/// Starts a scan for `a`.
pub(crate) async fn start(
    state: &State,
    a: &Access,
    req: ScanRequest,
    scheduled: bool,
) -> Result<ScanStarted, AppError> {
    // The community counts trimmed, here and in `ask_router`.
    let community = req
        .snmp_community
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string);
    if community.as_ref().is_some_and(|c| c.len() > MAX_COMMUNITY) {
        return Err(AppError::bad_request("the SNMP community is too long"));
    }
    let relay = state.relay.clone();
    let p = plan(
        &req,
        state.discovery.config.max_addresses,
        |ip| relay.refuses(IpAddr::V4(ip)).is_some(),
        |port| relay.config.port_allowed(port),
    )?;
    let scan = Arc::new(Scan {
        id: Uuid::new_v4(),
        owner: a.uid.clone(),
        owner_is_admin: a.is_admin,
        email: a.email.clone(),
        targets: req.targets.trim().to_string(),
        scheduled,
        started_ms: now_ms(),
        attached: p.addresses.first().is_some_and(|ip| {
            opnterm_scan::interfaces()
                .iter()
                .any(|i| i.network.contains(*ip))
        }),
        progress: Mutex::new(Progress {
            state: ScanState::Running,
            ended_ms: None,
            done: 0,
            total: p.addresses.len() as u32,
            seq: 0,
            devices: HashMap::new(),
            remembered: HashMap::new(),
            result: None,
            stopped: None,
            checked: Vec::new(),
            last: None,
        }),
        stopping: tokio::sync::Notify::new(),
    });
    state
        .discovery
        .scans
        .add(scan.clone())
        .map_err(|e| AppError::Api(ErrorCode::BadRequest, e))?;
    let (id, who, targets, started) = (
        scan.id.to_string(),
        a.clone(),
        scan.targets.clone(),
        scan.started_ms,
    );
    if let Err(e) = state
        .db
        .call(move |c| super::log_start(c, &id, &who, &targets, started, scheduled))
        .await
    {
        lock(&state.discovery.scans.map).remove(&scan.id);
        return Err(e);
    }
    let answer = ScanStarted {
        id: scan.id,
        total: p.addresses.len() as u32,
        left_out: p.left_out,
    };
    let opts = options(
        &p,
        community.map(Community),
        state.discovery.config.test_routers.clone(),
    );
    tracing::info!(
        "discovery scan started: {} addresses{}",
        p.addresses.len(),
        if scheduled { " (scheduled)" } else { "" }
    );
    tokio::spawn(run(state.clone(), a.clone(), scan, p, opts));
    Ok(answer)
}

/// Runs the scan, then remembers what it found.
async fn run(state: State, a: Access, scan: Arc<Scan>, plan: Plan, opts: ScanOptions) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let task = tokio::spawn(opnterm_scan::scan(plan.addresses.clone(), opts, tx));
    let mut finished = None;
    loop {
        let ev = tokio::select! {
            ev = rx.recv() => ev,
            () = scan.stopping.notified() => None,
        };
        let Some(ev) = ev else { break };
        let now = now_ms();
        match ev {
            ScanEvent::Progress { done, total } => {
                let mut p = lock(&scan.progress);
                p.done = done as u32;
                p.total = total as u32;
            }
            ScanEvent::Checked(addrs) => lock(&scan.progress).checked.extend(addrs),
            // Not drawn yet.
            ScanEvent::Ports { .. } | ScanEvent::Asked { .. } => {}
            ScanEvent::Answered(d) | ScanEvent::Updated(d) => {
                scan.update(from_scan(*d, now, &plan.ports));
            }
            ScanEvent::Found { devices } => {
                for d in devices {
                    scan.update(from_scan(d, now, &plan.ports));
                }
            }
            ScanEvent::Finished {
                devices,
                ping_available,
                refusals_ignored,
            } => {
                for d in devices.iter().cloned() {
                    scan.update(from_scan(d, now, &plan.ports));
                }
                let found: HashSet<Ipv4Addr> = devices.iter().map(|d| d.addr).collect();
                lock(&scan.progress).last = Some(devices);
                finished = Some((found, ping_available, refusals_ignored));
                break;
            }
        }
    }
    task.abort();
    let id = scan.id.to_string();
    let Some((found, ping_available, refusals_ignored)) = finished else {
        // Stopped (or the scanner ended without finishing).
        let why = {
            let mut p = lock(&scan.progress);
            p.state = ScanState::Stopped;
            p.ended_ms = Some(now_ms());
            p.stopped
        };
        let ended = now_ms();
        let found = scan.info(&a).found;
        let _ = state
            .db
            .call(move |c| super::log_end(c, &id, ended, found, "stopped"))
            .await;
        tracing::info!(
            "discovery scan stopped: {}",
            why.unwrap_or("it ended early")
        );
        return;
    };
    // The devices this scan found (the scanner's final list).
    let devices: Vec<DiscoveredDevice> = {
        let p = lock(&scan.progress);
        let mut v: Vec<DiscoveredDevice> = p
            .devices
            .iter()
            .filter(|(ip, _)| found.contains(ip))
            .map(|(_, (_, d))| d.clone())
            .collect();
        v.sort_by_key(DiscoveredDevice::ip);
        v
    };
    let typed = typed_networks(&scan.targets);
    let scanned = plan.addresses.clone();
    let probed = plan.ports.clone();
    let remembered = store::remember_scan(&state, &a, devices, scanned, typed, probed).await;
    let ended = now_ms();
    let (result, outcome, decorated) = match remembered {
        Ok(r) => (
            ScanResult {
                ping_available,
                refusals_ignored,
                summary: r.summary,
                networks: r.networks,
                gone: r.gone,
                error: None,
                router_answered: None,
            },
            "finished",
            r.devices,
        ),
        Err(e) => {
            tracing::warn!("discovery: could not remember a scan: {e}");
            (
                ScanResult {
                    ping_available,
                    refusals_ignored,
                    summary: vec![
                        "This scan was not remembered: the server could not save it.".into(),
                    ],
                    networks: Vec::new(),
                    gone: Vec::new(),
                    error: Some("the server could not save the scan".into()),
                    router_answered: None,
                },
                "not remembered",
                Vec::new(),
            )
        }
    };
    let count = {
        let mut p = lock(&scan.progress);
        p.seq += 1;
        let seq = p.seq;
        for d in decorated {
            if let Ok(ip) = d.addr.parse::<Ipv4Addr>() {
                if let Some((s, _)) = p.devices.get_mut(&ip) {
                    *s = seq;
                }
                p.remembered.insert(ip, d);
            }
        }
        p.state = ScanState::Finished;
        p.ended_ms = Some(ended);
        p.result = Some(result);
        found.len() as u32
    };
    let _ = state
        .db
        .call(move |c| super::log_end(c, &id, ended, count, outcome))
        .await;
    tracing::info!("discovery scan finished: {count} devices");
}

/// `POST /v1/discovery/scans`.
pub async fn create(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<ScanRequest>,
) -> Result<Json<ScanStarted>, AppError> {
    let a = access(&state, &user).await?;
    Ok(Json(start(&state, &a, req, false).await?))
}

/// `GET /v1/discovery/scans`: running and recent scans, newest first.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<ScanList>, AppError> {
    let a = access(&state, &user).await?;
    Ok(Json(ScanList {
        scans: state
            .discovery
            .scans
            .visible(&a)
            .iter()
            .map(|s| s.info(&a))
            .collect(),
    }))
}

#[derive(serde::Deserialize)]
pub struct After {
    #[serde(default)]
    after: u64,
}

fn scan_id(id: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(id).map_err(|_| AppError::code(ErrorCode::NotFound))
}

/// `GET /v1/discovery/scans/{id}?after=N`.
pub async fn events(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Json<ScanEvents>, AppError> {
    let a = access(&state, &user).await?;
    let scan = state
        .discovery
        .scans
        .get(scan_id(&id)?, &a)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    Ok(Json(scan.events(&a, q.after)))
}

/// `DELETE /v1/discovery/scans/{id}`: stops it.
pub async fn stop(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let a = access(&state, &user).await?;
    let scan = state
        .discovery
        .scans
        .get(scan_id(&id)?, &a)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    scan.stop("stopped by a person");
    Ok(Json(Empty {}))
}

/// The gateways the server may ask: each one the relay's address rules
/// allow, and no other (a gateway is on the server's own network, not
/// among the scanned addresses, and the relay's rules cover what the
/// server may talk to).
fn routers_to_ask(gateways: Vec<Ipv4Addr>, refuses: impl Fn(Ipv4Addr) -> bool) -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = gateways.into_iter().filter(|g| !refuses(*g)).collect();
    v.sort();
    v.dedup();
    v
}

/// What a finished ask says about the routers: `Some(true)` when a router
/// answered, `Some(false)` when routers were asked and none did, and
/// `None` when no router was asked (the relay refused every gateway, or
/// there is none) or the ask was stopped before it said.
fn router_answer(asked: Option<bool>, routers_asked: usize) -> Option<bool> {
    match asked {
        Some(true) => Some(true),
        Some(false) if routers_asked > 0 => Some(false),
        _ => None,
    }
}

/// Asks the finished scan's devices, and `routers` (the server's own
/// gateways the relay allows), over SNMP, on `port`. Routers may only
/// tell about what the scan covered. The community is used and dropped,
/// never logged or stored.
async fn ask(scan: Arc<Scan>, community: Community, routers: Vec<Ipv4Addr>, port: u16) {
    let devices = lock(&scan.progress).last.clone().unwrap_or_default();
    // A stop asked for before this began is not for this (`resume` clears
    // `stopped`); one that came after `resume` has set `stopped`, and the
    // ask does not begin.
    let _ = tokio::time::timeout(std::time::Duration::ZERO, scan.stopping.notified()).await;
    let routers_asked = routers.len();
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let already_stopped = lock(&scan.progress).stopped.is_some();
    let task = tokio::spawn(async move {
        if !already_stopped {
            opnterm_scan::ask_snmp_at(devices, community, &routers, port, ASK_LIMIT, tx).await;
        }
    });
    // Set only by the scanner saying so; a stop leaves it `None`.
    let mut answered: Option<bool> = None;
    loop {
        let ev = tokio::select! {
            ev = rx.recv() => ev,
            () = scan.stopping.notified() => None,
        };
        match ev {
            Some(ScanEvent::Updated(d)) => {
                scan.learn(from_scan(*d, now_ms(), &[]));
            }
            Some(ScanEvent::Asked { router_answered }) => answered = Some(router_answered),
            Some(ScanEvent::Finished { .. }) | None => break,
            Some(_) => {}
        }
    }
    task.abort();
    let mut p = lock(&scan.progress);
    p.seq += 1;
    p.state = if p.stopped.is_some() {
        ScanState::Stopped
    } else {
        ScanState::Finished
    };
    p.ended_ms = Some(now_ms());
    if let Some(r) = p.result.as_mut() {
        r.router_answered = router_answer(answered, routers_asked);
    }
    drop(p);
    tracing::info!("discovery scan asked over SNMP");
}

/// `POST /v1/discovery/scans/{id}/snmp`: the scan's owner asks its devices
/// and router over SNMP; the scan runs again until done.
pub async fn ask_router(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<SnmpRequest>,
) -> Result<Json<Empty>, AppError> {
    let a = access(&state, &user).await?;
    // Only the owner: seeing a scan (Shared inventory, an admin) is not it.
    let scan = state
        .discovery
        .scans
        .get(scan_id(&id)?, &a)
        .filter(|s| s.owner == a.uid)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    let community = req.snmp_community.trim();
    if community.is_empty() || community.len() > MAX_COMMUNITY {
        return Err(AppError::bad_request(
            "the SNMP community is empty or too long",
        ));
    }
    state
        .discovery
        .scans
        .resume(&scan)
        .map_err(|e| AppError::Api(ErrorCode::BadRequest, e))?;
    // The server's own gateways, each kept only if the relay lets it
    // reach that address.
    let cfg = &state.discovery.config;
    let gateways: Vec<Ipv4Addr> = match &cfg.test_routers {
        Some(l) => l.clone(),
        None => tokio::task::spawn_blocking(opnterm_scan::netinfo::gateways)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|g| g.addr)
            .collect(),
    };
    let relay = state.relay.clone();
    let routers = routers_to_ask(gateways, |ip| relay.refuses(IpAddr::V4(ip)).is_some());
    let port = cfg
        .test_snmp_port
        .unwrap_or(opnterm_scan::names::snmp::PORT);
    // The audit trail: who asked which scan's devices (never the community).
    let (id, who, targets, now) = (
        scan.id.to_string(),
        a.clone(),
        scan.targets.clone(),
        now_ms(),
    );
    let found = scan.info(&a).found;
    let _ = state
        .db
        .call(move |c| super::log_ask(c, &id, &who, &targets, now, found))
        .await;
    tokio::spawn(ask(scan, Community(community.to_string()), routers, port));
    Ok(Json(Empty {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(s: &str) -> Network {
        let (a, p) = s.split_once('/').unwrap();
        Network::new(a.parse().unwrap(), p.parse().unwrap()).unwrap()
    }

    fn req(targets: &str, ports: Option<&str>) -> ScanRequest {
        ScanRequest {
            targets: targets.into(),
            ports: ports.map(str::to_string),
            snmp_community: None,
        }
    }

    #[test]
    fn where_an_address_is_remembered() {
        let ip: Ipv4Addr = "192.168.1.20".parse().unwrap();
        let own = [
            net("192.168.0.0/16"),
            net("192.168.1.0/24"),
            net("10.0.0.0/8"),
        ];
        assert_eq!(network_of(ip, &own, &[]), net("192.168.1.0/24"));
        assert_eq!(
            network_of(ip, &[], &[net("192.168.0.0/22")]),
            net("192.168.0.0/22")
        );
        // Too wide to be one network: its /24.
        assert_eq!(
            network_of(ip, &[], &[net("192.0.0.0/8")]),
            net("192.168.1.0/24")
        );
        assert_eq!(
            typed_networks("192.168.0.0/22, 10.0.0.5-10.0.0.9 bad/xx"),
            vec![net("192.168.0.0/22")]
        );
    }

    #[test]
    fn the_relay_rules_limit_a_scan() {
        let p = plan(
            &req("10.0.0.1-10.0.0.4", Some("22, 80, 443")),
            1024,
            |ip| ip == Ipv4Addr::new(10, 0, 0, 1),
            |port| port != 80,
        )
        .unwrap();
        assert_eq!(p.addresses.len(), 3);
        assert_eq!(p.left_out, 1);
        assert_eq!(p.ports, vec![22, 443]);
        let e = plan(&req("10.0.0.1", None), 1024, |_| true, |_| true).unwrap_err();
        assert!(matches!(e, AppError::Api(ErrorCode::RelayRefused, _)));
        let e = plan(&req("10.0.0.1", Some("80")), 1024, |_| false, |p| p != 80).unwrap_err();
        assert!(matches!(e, AppError::Api(ErrorCode::RelayRefused, _)));
    }

    #[test]
    fn the_first_look_keeps_to_the_relay_rules_too() {
        let find = opnterm_scan::FIND_PORTS;
        // The default list: its few first-look ports, minus the refused.
        let p = plan(&req("10.0.0.1", None), 1024, |_| false, |port| port != 22).unwrap();
        assert!(!p.find_ports.contains(&22) && !p.ports.contains(&22));
        assert_eq!(p.find_ports.len(), find.len() - 1);
        // Nothing of the usual first look allowed: the first look uses the
        // allowed ports.
        let p = plan(
            &req("10.0.0.1", None),
            1024,
            |_| false,
            |port| !find.contains(&port),
        )
        .unwrap();
        assert!(!p.ports.is_empty() && p.find_ports == p.ports);
        assert!(p.find_ports.iter().all(|port| !find.contains(port)));
        // Their own ports are the only ones tried.
        let p = plan(&req("10.0.0.1", Some("22, 80")), 1024, |_| false, |_| true).unwrap();
        assert_eq!((p.find_ports, p.ports), (vec![22, 80], vec![22, 80]));
    }

    /// No ports typed: the useful list, looked at in two steps.
    #[test]
    fn no_ports_means_the_useful_list() {
        let p = plan(&req("10.0.0.1", None), 1024, |_| false, |_| true).unwrap();
        assert_eq!(p.ports, opnterm_scan::USEFUL_PORTS);
        assert_eq!(p.find_ports, opnterm_scan::FIND_PORTS);
        assert!(!p.own_list);
        // Allowed ports only, and when the rules leave no usual first-look
        // port, the first look tries the allowed ports (ping alone would
        // miss devices that ignore it).
        let only = |port: u16| port == 21 || port == 25;
        let p = plan(&req("10.0.0.1", Some("  ")), 1024, |_| false, only).unwrap();
        assert_eq!(
            (p.ports.clone(), p.find_ports),
            (vec![21, 25], vec![21, 25])
        );
        // None of the useful list allowed: refused, as before.
        let e = plan(&req("10.0.0.1", None), 1024, |_| false, |p| p == 7).unwrap_err();
        assert!(matches!(e, AppError::Api(ErrorCode::RelayRefused, _)));
    }

    /// The relay's port rules hold for the first look and the rest.
    #[test]
    fn port_rules_apply_to_finding() {
        let p = plan(&req("10.0.0.1", None), 1024, |_| false, |port| port == 22).unwrap();
        assert_eq!((p.ports, p.find_ports), (vec![22], vec![22]));
        let p = plan(
            &req("10.0.0.1", Some("22, 80, 445")),
            1024,
            |_| false,
            |port| port == 22,
        )
        .unwrap();
        assert_eq!((p.ports, p.find_ports), (vec![22], vec![22]));
    }

    /// With 445 not allowed, no scan option has it, so the Windows
    /// questions (asked only of an open 445 in the scan's ports) never
    /// run. The assertions on the options carry this test: binding a
    /// loopback 445 needs privileges (or is taken by file sharing), so
    /// the scan half often has nothing to connect to.
    #[tokio::test]
    async fn without_445_windows_is_not_asked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:445").ok();
        if let Some(l) = &listener {
            l.set_nonblocking(true).unwrap();
        }
        let refuse = |port: u16| port != 445;
        for typed in [None, Some("22, 445, 80")] {
            let p = plan(&req("127.0.0.1", typed), 1024, |_| false, refuse).unwrap();
            let o = options(&p, None, None);
            assert!(!o.ports.contains(&445) && !o.find_ports.contains(&445));
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            tokio::spawn(opnterm_scan::scan(p.addresses.clone(), o, tx));
            let mut end = None;
            while let Some(ev) = rx.recv().await {
                if let ScanEvent::Finished { devices, .. } = ev {
                    end = Some(devices);
                    break;
                }
            }
            let devices = end.expect("the scan finished");
            assert!(devices.iter().all(|d| d.smb.is_none()), "{devices:?}");
        }
        if let Some(l) = listener {
            // Nothing even connected to it.
            assert!(l.accept().is_err());
        }
    }

    /// Only gateways the relay allows are asked; none left, none asked.
    #[test]
    fn a_refused_gateway_is_not_asked() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let refuses = |a: Ipv4Addr| a == ip("10.9.9.1");
        assert_eq!(
            routers_to_ask(
                vec![ip("10.9.9.1"), ip("10.9.8.1"), ip("10.9.8.1")],
                refuses
            ),
            vec![ip("10.9.8.1")]
        );
        assert!(routers_to_ask(vec![ip("10.9.9.1")], refuses).is_empty());
    }

    /// What the page is told about the routers.
    #[test]
    fn the_router_answer_is_none_unless_a_router_was_asked() {
        assert_eq!(router_answer(Some(true), 1), Some(true));
        assert_eq!(router_answer(Some(false), 2), Some(false));
        // No router was asked: nothing to say about one.
        assert_eq!(router_answer(Some(false), 0), None);
        // A stop before the ask said anything.
        assert_eq!(router_answer(None, 2), None);
    }

    /// Their own ports wait as long as they always did.
    #[test]
    fn own_ports_keep_the_connect_timeout() {
        let p = plan(&req("10.0.0.1", Some("22")), 1024, |_| false, |_| true).unwrap();
        let o = options(&p, None, None);
        assert_eq!(o.find_timeout, o.connect_timeout);
        let p = plan(&req("10.0.0.1", None), 1024, |_| false, |_| true).unwrap();
        let o = options(&p, None, None);
        assert!(o.find_timeout < o.connect_timeout);
    }

    #[test]
    fn all_ports_is_limited_to_sixteen_addresses() {
        let all = Some("1-65535");
        let e = plan(&req("10.0.0.0/24", all), 1024, |_| false, |_| true).unwrap_err();
        match e {
            AppError::Told(ErrorCode::BadRequest, m) => assert_eq!(
                m,
                "All ports scans at most 16 addresses at a time; this range has 254."
            ),
            e => panic!("{e:?}"),
        }
        let p = plan(&req("10.0.0.1-10.0.0.16", all), 1024, |_| false, |_| true).unwrap();
        assert_eq!((p.addresses.len(), p.ports.len()), (16, 65535));
        // 1024 ports or fewer: the usual address limit only.
        let p = plan(
            &req("10.0.0.0/24", Some("1-1024")),
            1024,
            |_| false,
            |_| true,
        )
        .unwrap();
        assert_eq!(p.addresses.len(), 254);
    }

    #[test]
    fn the_size_limit() {
        let e = plan(&req("10.0.0.0/24", None), 100, |_| false, |_| true).unwrap_err();
        match e {
            AppError::Told(ErrorCode::BadRequest, m) => assert!(m.contains("at most 100"), "{m}"),
            e => panic!("{e:?}"),
        }
        let e = plan(&req("not an address", None), 100, |_| false, |_| true).unwrap_err();
        assert!(matches!(e, AppError::Told(ErrorCode::BadRequest, _)));
        let e = plan(&req("10.0.0.1", Some("0")), 100, |_| false, |_| true).unwrap_err();
        assert!(matches!(e, AppError::Told(ErrorCode::BadRequest, _)));
    }
}
