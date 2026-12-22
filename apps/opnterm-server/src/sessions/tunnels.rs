// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tunnels the server runs: a host's forwards (like `ssh -L`) on one SSH
//! connection signed in with the login its workspace has for it, running
//! with no device on and again after a restart. They follow the host: one
//! that changed is connected to again, one that was deleted stops them.
//!
//! Where they listen (Q10): on a port from `OPNTERM_TUNNELS_PORTS`, on
//! every interface of the container, which inside Docker is the Docker
//! network only (or 127.0.0.1 with `OPNTERM_TUNNELS_LOOPBACK_ONLY`). An
//! admin can publish one: it moves to a free port of
//! `OPNTERM_TUNNELS_PUBLISHED_PORTS`, which compose maps to the server's
//! host. The two ranges never overlap, so nothing unpublished is ever on
//! a published port. No SOCKS and no remote forwards: those would let
//! others use the server's or the host's network.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_core::forward::{ForwardKind, ForwardState, PortForward};
use opnterm_core::model::Protocol;
use opnterm_proto::ErrorCode;
use opnterm_proto::level2::{
    MAX_TUNNEL_FORWARDS, PublishRequest, Tunnel, TunnelForward, TunnelList, TunnelRequest,
    TunnelState,
};
use opnterm_ssh::forward::{ChannelOpener, Forwards};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use super::permitted_any;
use super::work::{self, Mark, WorkError};
use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::config::SessionsConfig;
use crate::error::AppError;
use crate::hub::open;

/// Waits before trying a failed tunnel again (doubling up to the most).
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MOST: Duration = Duration::from_secs(5 * 60);
/// How often a host's tunnels look whether the host changed.
const LOOK: Duration = Duration::from_secs(30);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Live {
    state: TunnelState,
    connections: u32,
    error: Option<String>,
}

/// A host's running tunnels; dropping it stops them.
struct Runner(tokio::task::JoinHandle<()>);

impl Drop for Runner {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One row of `server_tunnels`.
#[derive(Clone, Debug)]
struct Row {
    id: Uuid,
    user: String,
    host: Uuid,
    to_host: String,
    to_port: u16,
    port: u16,
    published: bool,
    email: Option<String>,
}

/// The tunnels running now, and how each is doing.
pub struct Tunnels {
    config: SessionsConfig,
    runners: Mutex<HashMap<(String, Uuid), Runner>>,
    status: Arc<Mutex<HashMap<Uuid, Live>>>,
}

impl Tunnels {
    pub fn new(config: SessionsConfig) -> Tunnels {
        Tunnels {
            config,
            runners: Mutex::new(HashMap::new()),
            status: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// (Re)starts the tunnels of `host` from the database: after they
    /// changed, or one was published.
    pub async fn refresh(&self, state: &State, uid: &str, host: Uuid) {
        self.stop_host(uid, host);
        let rows = match rows_of(state, Some((uid, host))).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("tunnels: {e}");
                return;
            }
        };
        if rows.is_empty() {
            return;
        }
        {
            let mut st = lock(&self.status);
            for r in &rows {
                st.insert(
                    r.id,
                    Live {
                        state: TunnelState::Starting,
                        connections: 0,
                        error: None,
                    },
                );
            }
        }
        let task = tokio::spawn(run(
            state.clone(),
            uid.to_string(),
            host,
            rows,
            self.status.clone(),
            self.config.tunnels_loopback,
        ));
        lock(&self.runners).insert((uid.to_string(), host), Runner(task));
    }

    fn running(&self, uid: &str, host: Uuid) -> bool {
        lock(&self.runners).contains_key(&(uid.to_string(), host))
    }

    pub fn stop_host(&self, uid: &str, host: Uuid) {
        lock(&self.runners).remove(&(uid.to_string(), host));
    }

    pub fn stop_user(&self, uid: &str) {
        lock(&self.runners).retain(|(u, _), _| u != uid);
    }

    pub fn stop_all(&self) {
        lock(&self.runners).clear();
        lock(&self.status).clear();
    }

    fn live(&self, id: Uuid) -> Live {
        lock(&self.status).get(&id).cloned().unwrap_or(Live {
            state: TunnelState::Starting,
            connections: 0,
            error: None,
        })
    }

    fn list(&self, rows: Vec<Row>, admin: bool) -> TunnelList {
        TunnelList {
            tunnels: rows
                .into_iter()
                .map(|r| {
                    let l = self.live(r.id);
                    Tunnel {
                        id: r.id,
                        host: r.host,
                        to_host: r.to_host,
                        to_port: r.to_port,
                        port: r.port,
                        published: r.published,
                        state: l.state,
                        connections: l.connections,
                        error: l.error,
                        email: if admin { r.email } else { None },
                    }
                })
                .collect(),
            published_ports: self.config.published_ports,
        }
    }
}

/// Starts the tunnels of every moved account that may use server sessions
/// (the server started, or an admin turned them on). What runs stays as it
/// is.
pub async fn start_all(state: &State) {
    match open::moved_accounts(state).await {
        Ok(all) => {
            for uid in all {
                start_user(state, &uid).await;
            }
        }
        Err(e) => tracing::warn!("tunnels: {e}"),
    }
}

/// [`start_all`] for one account.
pub async fn start_user(state: &State, uid: &str) {
    if open::require_moved(state, uid).await.is_err()
        || !permitted_any(state, uid).await.unwrap_or(false)
    {
        return;
    }
    let rows = match rows_of(state, None).await {
        Ok(r) => r,
        Err(e) => return tracing::warn!("tunnels: {e}"),
    };
    let mine = rows.into_iter().filter(|r| r.user == uid).map(|r| r.host);
    for host in mine.collect::<HashSet<Uuid>>() {
        if !state.tunnels.running(uid, host) {
            state.tunnels.refresh(state, uid, host).await;
        }
    }
}

fn set(status: &Mutex<HashMap<Uuid, Live>>, id: Uuid, l: Live) {
    lock(status).insert(id, l);
}

fn fail_all(status: &Mutex<HashMap<Uuid, Live>>, rows: &[Row], why: &str) {
    for r in rows {
        set(
            status,
            r.id,
            Live {
                state: TunnelState::Failed,
                connections: 0,
                error: Some(why.to_string()),
            },
        );
    }
}

/// Keeps a host's tunnels running until stopped.
async fn run(
    state: State,
    uid: String,
    host: Uuid,
    rows: Vec<Row>,
    status: Arc<Mutex<HashMap<Uuid, Live>>>,
    loopback: bool,
) {
    let forwards: Vec<PortForward> = rows
        .iter()
        .map(|r| PortForward {
            kind: ForwardKind::Local {
                host: r.to_host.clone(),
                port: r.to_port,
            },
            listen_port: r.port,
            allow_others: r.published || !loopback,
            enabled: true,
        })
        .collect();
    let mut wait = RETRY_FIRST;
    loop {
        let tried = mark(&state, &uid, host).await;
        match work::ssh(&state, &uid, host).await {
            Err(e) => {
                fail_all(&status, &rows, &e.text());
                if !matches!(e, WorkError::Host(_)) {
                    wait = RETRY_MOST;
                }
            }
            Ok((client, now)) => {
                wait = RETRY_FIRST;
                let opener: Arc<dyn ChannelOpener> = client.clone();
                let fw = Forwards::start(opener, &forwards).await;
                let mut rx = fw.subscribe();
                let closed = client.closed();
                tokio::pin!(closed);
                let mut changed = false;
                let mut look = tokio::time::interval(work::tick(LOOK));
                loop {
                    let all = rx.borrow_and_update().clone();
                    for (r, s) in rows.iter().zip(all) {
                        let (state, error) = match s.state {
                            ForwardState::Starting => (TunnelState::Starting, None),
                            ForwardState::Listening => (TunnelState::Listening, s.last_error),
                            ForwardState::Failed(why) => (TunnelState::Failed, Some(why)),
                            ForwardState::Stopped => {
                                (TunnelState::Failed, Some("stopped".to_string()))
                            }
                        };
                        set(
                            &status,
                            r.id,
                            Live {
                                state,
                                connections: s.connections,
                                error,
                            },
                        );
                    }
                    tokio::select! {
                        news = rx.changed() => if news.is_err() { break },
                        why = &mut closed => {
                            fail_all(&status, &rows, &format!("the connection closed: {why}"));
                            break;
                        }
                        _ = look.tick() => match work::ready(&state, &uid, host).await {
                            Ok(r) if r.mark == now => {}
                            Ok(_) => {
                                fail_all(&status, &rows, "the host was changed: connecting again");
                                changed = true;
                                break;
                            }
                            Err(e) => {
                                fail_all(&status, &rows, &e.text());
                                break;
                            }
                        },
                    }
                }
                drop(fw);
                client.close().await;
                if changed {
                    continue;
                }
            }
        }
        // Sooner when the host changes: its key was trusted, say.
        let until = tokio::time::Instant::now() + wait;
        while tokio::time::Instant::now() < until {
            tokio::time::sleep(work::tick(LOOK).min(wait)).await;
            if mark(&state, &uid, host).await != tried {
                wait = RETRY_FIRST;
                break;
            }
        }
        wait = (wait * 2).min(RETRY_MOST);
    }
}

/// How `host` is reached now; `None`: the server can't.
async fn mark(state: &State, uid: &str, host: Uuid) -> Option<Mark> {
    work::ready(state, uid, host).await.ok().map(|r| r.mark)
}

async fn rows_of(state: &State, of: Option<(&str, Uuid)>) -> Result<Vec<Row>, AppError> {
    let of = of.map(|(u, h)| (u.to_string(), h.to_string()));
    state
        .db
        .call(move |c| {
            let sql = "SELECT t.id, t.user_id, t.host, t.to_host, t.to_port, t.port,
                       t.published, u.email
                       FROM server_tunnels t JOIN users u ON u.id = t.user_id";
            let mut out = Vec::new();
            let mut push = |r: &rusqlite::Row<'_>| -> rusqlite::Result<()> {
                let id: String = r.get(0)?;
                let host: String = r.get(2)?;
                if let (Ok(id), Ok(host)) = (Uuid::parse_str(&id), Uuid::parse_str(&host)) {
                    out.push(Row {
                        id,
                        user: r.get(1)?,
                        host,
                        to_host: r.get(3)?,
                        to_port: r.get(4)?,
                        port: r.get(5)?,
                        published: r.get(6)?,
                        email: r.get(7)?,
                    });
                }
                Ok(())
            };
            match of {
                Some((u, h)) => {
                    let mut st = c.prepare(&format!(
                        "{sql} WHERE t.user_id = ?1 AND t.host = ?2 ORDER BY t.port"
                    ))?;
                    let mut rows = st.query(params![u, h])?;
                    while let Some(r) = rows.next()? {
                        push(r)?;
                    }
                }
                None => {
                    let mut st = c.prepare(&format!("{sql} ORDER BY u.email, t.port"))?;
                    let mut rows = st.query([])?;
                    while let Some(r) = rows.next()? {
                        push(r)?;
                    }
                }
            }
            Ok(out)
        })
        .await
}

/// A free port in `range`, given the ports in use.
fn free_port(range: (u16, u16), used: &HashSet<u16>) -> Option<u16> {
    (range.0..=range.1).find(|p| !used.contains(p))
}

fn used_ports(c: &rusqlite::Connection) -> Result<HashSet<u16>, AppError> {
    let mut st = c.prepare("SELECT port FROM server_tunnels")?;
    let ports = st
        .query_map([], |r| r.get::<_, u16>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(ports)
}

fn check(f: &TunnelForward) -> Result<(), AppError> {
    if f.to_port == 0
        || f.to_host.len() > 253
        || crate::relay::clean_host(&f.to_host).is_none_or(|h| h != f.to_host.trim())
    {
        return Err(AppError::bad_request(
            "a tunnel goes to a host name or address and a port",
        ));
    }
    Ok(())
}

/// `GET /v1/server-sessions/tunnels`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<TunnelList>, AppError> {
    open::require_moved(&state, &user.uid).await?;
    let rows = rows_of(&state, None).await?;
    let mine = rows.into_iter().filter(|r| r.user == user.uid).collect();
    Ok(Json(state.tunnels.list(mine, false)))
}

/// `PUT /v1/server-sessions/tunnels/{host}`: the host's forwards. Ports of
/// forwards that stay are kept.
pub async fn put(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
    ApiJson(req): ApiJson<TunnelRequest>,
) -> Result<Json<TunnelList>, AppError> {
    let host = Uuid::parse_str(&host).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    super::allowed(&state, &user.uid).await?;
    open::require_moved(&state, &user.uid).await?;
    // A deleted host's tunnels can still be removed.
    if !req.forwards.is_empty() {
        let (_, h) = open::host(&state, &user.uid, host).await?;
        if h.protocol != Protocol::Ssh {
            return Err(AppError::bad_request("tunnels go through SSH hosts"));
        }
    }
    if req.forwards.len() > MAX_TUNNEL_FORWARDS {
        return Err(AppError::bad_request("at most 16 tunnels per host"));
    }
    let mut wanted: Vec<TunnelForward> = Vec::new();
    for f in &req.forwards {
        check(f)?;
        let f = TunnelForward {
            to_host: f.to_host.trim().to_string(),
            to_port: f.to_port,
        };
        if !wanted.contains(&f) {
            wanted.push(f);
        }
    }
    let range = state.tunnels.config.tunnel_ports;
    let approval = req.approval;
    let (uid, h) = (user.uid.clone(), host.to_string());
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let mut st = tx.prepare(
                "SELECT id, to_host, to_port FROM server_tunnels WHERE user_id = ?1 AND host = ?2",
            )?;
            let have: Vec<(String, String, u16)> = st
                .query_map(params![uid, h], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?;
            drop(st);
            // Starting a tunnel may need an approval (#110); removing
            // one never does.
            let adds = wanted.iter().any(|w| {
                !have
                    .iter()
                    .any(|(_, th, tp)| th == &w.to_host && *tp == w.to_port)
            });
            if adds {
                crate::approvals::consume(
                    &tx,
                    &uid,
                    host,
                    opnterm_proto::approvals::ActionKind::Tunnel,
                    approval,
                )?;
            }
            for (id, to_host, to_port) in &have {
                let stays = wanted
                    .iter()
                    .any(|w| &w.to_host == to_host && w.to_port == *to_port);
                if !stays {
                    tx.execute("DELETE FROM server_tunnels WHERE id = ?1", [id])?;
                }
            }
            let mut used = used_ports(&tx)?;
            for w in &wanted {
                let exists = have
                    .iter()
                    .any(|(_, th, tp)| th == &w.to_host && *tp == w.to_port);
                if exists {
                    continue;
                }
                let port = free_port(range, &used).ok_or(AppError::Api(
                    ErrorCode::ServerSessionsBusy,
                    "the server has no free tunnel port",
                ))?;
                used.insert(port);
                tx.execute(
                    "INSERT INTO server_tunnels (id, user_id, host, to_host, to_port, port)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        Uuid::new_v4().to_string(),
                        uid,
                        h,
                        w.to_host,
                        w.to_port,
                        port
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    state.tunnels.refresh(&state, &user.uid, host).await;
    tracing::info!("tunnels set for a host");
    list(S(state), user).await
}

/// `GET /v1/admin/tunnels`: every account's.
pub async fn admin_list(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<TunnelList>, AppError> {
    let rows = rows_of(&state, None).await?;
    Ok(Json(state.tunnels.list(rows, true)))
}

/// `PUT /v1/admin/tunnels/{id}/publish`: moves the tunnel to a published
/// port (reachable on the server's host), or back to the Docker network.
pub async fn admin_publish(
    S(state): S<State>,
    admin: AdminUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<PublishRequest>,
) -> Result<Json<TunnelList>, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    let config = state.tunnels.config.clone();
    let range = if req.published {
        config.published_ports.ok_or(AppError::bad_request(
            "publishing is off: on the server's host, run opnterm-server publish PORT",
        ))?
    } else {
        config.tunnel_ports
    };
    let (user, host): (String, String) = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let row: Option<(String, String, bool)> = tx
                .query_row(
                    "SELECT user_id, host, published FROM server_tunnels WHERE id = ?1",
                    [id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (user, host, published) = row.ok_or(AppError::code(ErrorCode::NotFound))?;
            if published != req.published {
                let used = used_ports(&tx)?;
                let port = free_port(range, &used).ok_or(AppError::Api(
                    ErrorCode::ServerSessionsBusy,
                    "no free port in that range",
                ))?;
                tx.execute(
                    "UPDATE server_tunnels SET published = ?2, port = ?3 WHERE id = ?1",
                    params![id.to_string(), req.published, port],
                )?;
            }
            tx.commit()?;
            Ok((user, host))
        })
        .await?;
    if let Ok(h) = Uuid::parse_str(&host) {
        state.tunnels.refresh(&state, &user, h).await;
    }
    tracing::info!(
        "a tunnel was {} by an admin",
        if req.published {
            "published"
        } else {
            "unpublished"
        }
    );
    admin_list(S(state), admin).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_and_checks() {
        let used: HashSet<u16> = [20000, 20001].into();
        assert_eq!(free_port((20000, 20002), &used), Some(20002));
        assert_eq!(free_port((20000, 20001), &used), None);
        let f = |h: &str, p| TunnelForward {
            to_host: h.into(),
            to_port: p,
        };
        assert!(check(&f("db.lan", 5432)).is_ok());
        assert!(check(&f("10.0.0.5", 80)).is_ok());
        assert!(check(&f("db.lan", 0)).is_err());
        assert!(check(&f("a b", 80)).is_err());
        assert!(check(&f("", 80)).is_err());
    }
}
