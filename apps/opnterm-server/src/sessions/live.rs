// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sessions running on the server (phase S2).
//!
//! A start names a host of a workspace the server was handed (#131), or
//! uses up a handoff: the server checks the first hop against the relay's
//! policy, connects with the apps' SSH or Telnet client and forgets
//! the credential once signed in. A terminal keeps running with nobody
//! attached: its output goes into a [`Screen`] (screen and scrollback) and
//! out to every attached device ([`super::attach`]). A Files session holds
//! only the SSH connection, for SFTP, and ends shortly after its last
//! viewer leaves.
//!
//! A session ends when the host ends it, someone ends it, nobody has been
//! attached for `OPNTERM_SESSIONS_IDLE_HOURS`, the account may no longer
//! use server sessions (taken away, disabled, the level turned off), or
//! the server stops. Nothing about a session is written to disk except
//! the metadata log.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State as S};
use bytes::Bytes;
use opnterm_core::hub_target::TargetUse;
use opnterm_core::session::{CloseReason, SessionEvent, SessionInput, TermSize};
use opnterm_proto::server_sessions::{
    Kind, Level, Protocol, Running as RunningInfo, RunningList, Size, StartRequest, StartResponse,
    Target,
};
use opnterm_proto::{Empty, ErrorCode};
use opnterm_ssh::client::SshClient;
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

use super::connect::{self, Failure, MAX_HOPS, OPEN_TIMEOUT};
use super::screen::Screen;
use super::{Handoff, log, permitted, permitted_any};
use crate::api::{ApiJson, AuthUser, State};
use crate::config::SessionsConfig;
use crate::error::AppError;
use crate::hub;
use crate::{now, relay};

/// Output chunks a viewer may fall behind before it gets the screen again.
const OUTPUT_BACKLOG: usize = 256;
/// Devices attached to one session at once.
pub const MAX_VIEWERS: u32 = 8;
/// A Files session ends this long after its last viewer left.
const FILES_LINGER_SECS: i64 = 60;
/// How long ending waits for the host to close the shell.
const END_GRACE: Duration = Duration::from_secs(5);
/// Longest command a terminal may run instead of the shell.
const MAX_COMMAND: usize = 4096;
/// The size of a terminal started without one.
const DEFAULT_SIZE: Size = Size { cols: 80, rows: 24 };

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A terminal's live parts.
pub struct Terminal {
    pub screen: Mutex<Screen>,
    /// Output as it arrives, for attached viewers.
    pub output: broadcast::Sender<Bytes>,
    pub input: mpsc::Sender<SessionInput>,
}

impl Terminal {
    /// Takes `size` (the screen and the host's terminal), unless it already
    /// has it. Returns whether it changed.
    pub async fn resize(&self, size: Size) -> bool {
        let size = size.clamped();
        let changed = {
            let mut s = lock(&self.screen);
            let changed = s.size() != size;
            s.resize(size);
            changed
        };
        if changed {
            let _ = self.input.send(SessionInput::Resize(term_size(size))).await;
        }
        changed
    }

    /// Makes a full-screen program draw itself again (it gets two size
    /// changes), so a viewer that just attached gets its scroll regions
    /// and the like.
    pub async fn nudge(&self) {
        let size = lock(&self.screen).size();
        if size.rows < 2 {
            return;
        }
        let smaller = Size {
            cols: size.cols,
            rows: size.rows - 1,
        };
        let _ = self
            .input
            .send(SessionInput::Resize(term_size(smaller)))
            .await;
        let _ = self.input.send(SessionInput::Resize(term_size(size))).await;
    }
}

fn term_size(s: Size) -> TermSize {
    TermSize {
        cols: s.cols,
        rows: s.rows,
        px_width: 0,
        px_height: 0,
    }
}

pub struct Running {
    pub id: Uuid,
    pub user: String,
    pub host: Uuid,
    pub level: Level,
    /// Started by the host's id: no level decides whether it may run.
    pub by_host: bool,
    pub kind: Kind,
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    pub started: i64,
    /// It runs tmux (started with a command): it may stay unattended for
    /// longer (#116).
    pub tmux: bool,
    active: AtomicI64,
    viewers: AtomicU32,
    pub terminal: Option<Terminal>,
    /// The host's SSH connection (SSH hosts).
    pub ssh: Option<Arc<SshClient>>,
    /// Jump hosts a Telnet session runs through.
    _hops: Vec<Arc<SshClient>>,
    /// Asked to end, and why.
    stop: watch::Sender<Option<String>>,
    /// Has ended, and why.
    ended: watch::Sender<Option<String>>,
}

impl Running {
    pub fn info(&self) -> RunningInfo {
        RunningInfo {
            id: self.id,
            host: self.host,
            level: self.level,
            kind: self.kind,
            protocol: self.protocol,
            address: self.address.clone(),
            port: self.port,
            started: self.started,
            active: self.active.load(Ordering::Relaxed),
            viewers: self.viewers.load(Ordering::Relaxed),
            title: self.terminal.as_ref().and_then(|t| lock(&t.screen).title()),
        }
    }

    /// Someone attached, left or typed.
    pub fn touch(&self) {
        self.active.store(now(), Ordering::Relaxed);
    }

    /// Asks the session to end (the first reason wins).
    pub fn end(&self, reason: impl Into<String>) {
        let reason = reason.into();
        self.stop.send_if_modified(|r| {
            if r.is_none() {
                *r = Some(reason);
                true
            } else {
                false
            }
        });
    }

    /// Follows whether the session has ended.
    pub fn ended(&self) -> watch::Receiver<Option<String>> {
        self.ended.subscribe()
    }

    /// Counts a viewer in, while there is room.
    pub fn viewer(self: &Arc<Self>) -> Option<Viewer> {
        let added = self
            .viewers
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_VIEWERS).then_some(n + 1)
            })
            .is_ok();
        if !added {
            return None;
        }
        self.touch();
        Some(Viewer(self.clone()))
    }

    pub fn has_room(&self) -> bool {
        self.viewers.load(Ordering::Acquire) < MAX_VIEWERS
    }

    fn place(&self) -> Option<(String, u16)> {
        Some((self.address.clone(), self.port))
    }
}

/// An attached viewer; counted out when dropped.
pub struct Viewer(Arc<Running>);

impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.viewers.fetch_sub(1, Ordering::AcqRel);
        self.0.touch();
    }
}

#[derive(Default)]
struct Inner {
    running: HashMap<Uuid, Arc<Running>>,
    /// Starts under way, per account (they count against the limits).
    starting: HashMap<String, usize>,
}

/// The limits the environment sets (until an admin saves others).
pub fn limits_of(c: &SessionsConfig) -> opnterm_proto::server_sessions::Limits {
    let hours = |s: u64| u32::try_from(s / 3600).unwrap_or(u32::MAX).max(1);
    opnterm_proto::server_sessions::Limits {
        max_per_user: c.max_per_user as u32,
        max_total: c.max_total as u32,
        idle_hours: hours(c.idle_secs),
        idle_tmux_hours: hours(c.idle_tmux_secs),
    }
}

/// Every session running on the server.
pub struct Live {
    pub config: SessionsConfig,
    /// The limits in force: the environment's, or what an admin saved.
    limits: Mutex<opnterm_proto::server_sessions::Limits>,
    inner: Mutex<Inner>,
}

/// A place taken for a session that is starting; given back when dropped.
pub struct Reserved<'a> {
    live: &'a Live,
    user: String,
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        let mut i = lock(&self.live.inner);
        if let Some(n) = i.starting.get_mut(&self.user) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                i.starting.remove(&self.user);
            }
        }
    }
}

impl Live {
    pub fn new(config: SessionsConfig) -> Live {
        Live {
            limits: Mutex::new(limits_of(&config)),
            config,
            inner: Mutex::new(Inner::default()),
        }
    }

    /// The limits in force.
    pub fn limits(&self) -> opnterm_proto::server_sessions::Limits {
        *lock(&self.limits)
    }

    /// An admin saved other limits (or the server read them at start).
    /// Sessions already running keep running; new ones count against them.
    pub fn set_limits(&self, l: opnterm_proto::server_sessions::Limits) {
        *lock(&self.limits) = l;
    }

    /// Takes a place for a new session of `user`, within the limits.
    pub fn reserve(&self, user: &str) -> Result<Reserved<'_>, &'static str> {
        let mut i = lock(&self.inner);
        let total = i.running.len() + i.starting.values().sum::<usize>();
        let mine = i.running.values().filter(|r| r.user == user).count()
            + i.starting.get(user).copied().unwrap_or(0);
        let limits = self.limits();
        if total >= limits.max_total as usize {
            return Err("the server runs as many sessions as it allows");
        }
        if mine >= limits.max_per_user as usize {
            return Err("you have as many sessions running on the server as it allows");
        }
        *i.starting.entry(user.to_string()).or_default() += 1;
        Ok(Reserved {
            live: self,
            user: user.to_string(),
        })
    }

    fn insert(&self, r: Arc<Running>) {
        lock(&self.inner).running.insert(r.id, r);
    }

    fn remove(&self, id: Uuid) {
        lock(&self.inner).running.remove(&id);
    }

    /// The account's session `id`.
    pub fn get(&self, user: &str, id: Uuid) -> Option<Arc<Running>> {
        lock(&self.inner)
            .running
            .get(&id)
            .filter(|r| r.user == user)
            .cloned()
    }

    fn all(&self) -> Vec<Arc<Running>> {
        lock(&self.inner).running.values().cloned().collect()
    }

    /// The account's sessions, oldest first.
    pub fn of(&self, user: &str) -> Vec<Arc<Running>> {
        let mut v: Vec<_> = lock(&self.inner)
            .running
            .values()
            .filter(|r| r.user == user)
            .cloned()
            .collect();
        v.sort_by_key(|r| (r.started, r.id));
        v
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).running.len()
    }

    /// Ends every session of an account.
    pub fn end_user(&self, user: &str, reason: &str) {
        for r in self.all().into_iter().filter(|r| r.user == user) {
            r.end(reason);
        }
    }

    /// Ends every session at a level an admin turned off.
    pub fn end_level(&self, level: Level, reason: &str) {
        let at = |r: &Arc<Running>| !r.by_host && r.level == level;
        for r in self.all().into_iter().filter(at) {
            r.end(reason);
        }
    }

    /// Ends every session started by its host's id (server sessions are
    /// off altogether).
    pub fn end_by_host(&self, reason: &str) {
        for r in self.all().into_iter().filter(|r| r.by_host) {
            r.end(reason);
        }
    }

    /// Ends every session and waits (a few seconds at most) until they
    /// have, so their end is logged.
    pub async fn end_all(&self, reason: &str) {
        for r in self.all() {
            r.end(reason);
        }
        let deadline = tokio::time::Instant::now() + END_GRACE + Duration::from_secs(1);
        while self.len() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Ends idle terminals and Files sessions nobody uses any more.
    fn sweep_idle(&self, now: i64) {
        let limits = self.limits();
        for r in self.all() {
            if r.viewers.load(Ordering::Acquire) > 0 {
                continue;
            }
            let quiet = now - r.active.load(Ordering::Relaxed);
            match r.kind {
                Kind::Terminal
                    if quiet
                        >= 3600
                            * i64::from(if r.tmux {
                                limits.idle_tmux_hours
                            } else {
                                limits.idle_hours
                            }) =>
                {
                    let hours = if r.tmux {
                        limits.idle_tmux_hours
                    } else {
                        limits.idle_hours
                    };
                    r.end(format!(
                        "nobody attached for {hours} hour{}",
                        if hours == 1 { "" } else { "s" }
                    ));
                }
                Kind::Files if quiet >= FILES_LINGER_SECS => r.end("the Files tab closed"),
                _ => {}
            }
        }
    }
}

/// Ends sessions whose account may no longer use server sessions at their
/// level, and idle ones. Runs from the handoff sweeper.
pub async fn sweep(state: &State) {
    state.live.sweep_idle(now());
    let running = state.live.all();
    if running.is_empty() {
        return;
    }
    let allowed = state
        .db
        .call(|c| {
            let policy = super::read_policy(c)?;
            let mut st =
                c.prepare("SELECT id FROM users WHERE server_sessions = 1 AND disabled = 0")?;
            let ids = st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<std::collections::HashSet<_>, _>>()?;
            Ok((policy, ids))
        })
        .await;
    let Ok((policy, users)) = allowed else {
        return;
    };
    for r in running {
        let on = match r.level {
            _ if r.by_host => policy.per_session || policy.stored,
            Level::PerSession => policy.per_session,
            Level::Stored => policy.stored,
        };
        if !on {
            r.end("an admin turned server sessions off");
        } else if !users.contains(&r.user) {
            r.end("your account may no longer use server sessions");
        }
    }
}

/// What ended a terminal, in plain words.
fn close_text(reason: &CloseReason) -> String {
    match reason {
        CloseReason::Exited(Some(code)) => format!("the shell exited (status {code})"),
        CloseReason::Exited(None) => "the shell exited".into(),
        CloseReason::RemoteClosed => "the host closed the connection".into(),
        CloseReason::Timeout => "the host stopped answering".into(),
        CloseReason::Error(e) => format!("the connection failed: {e}"),
    }
}

/// Runs a terminal until it ends.
async fn run_terminal(state: State, r: Arc<Running>, mut events: mpsc::Receiver<SessionEvent>) {
    let term = r.terminal.as_ref().expect("a terminal session");
    let mut stop = r.stop.subscribe();
    let reason = loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Some(SessionEvent::Data(d)) => {
                    // Fed and sent under one lock, so a viewer attaching
                    // gets each byte once: in its snapshot or as output.
                    let mut s = lock(&term.screen);
                    s.advance(&d);
                    let _ = term.output.send(d);
                }
                Some(SessionEvent::Closed { reason }) => break close_text(&reason),
                None => break "the session ended".into(),
            },
            _ = stop.changed() => {
                let why = stop.borrow().clone().unwrap_or_else(|| "ended".into());
                let _ = term.input.send(SessionInput::Close).await;
                let _ = tokio::time::timeout(END_GRACE, async {
                    while let Some(ev) = events.recv().await {
                        if matches!(ev, SessionEvent::Closed { .. }) {
                            break;
                        }
                    }
                })
                .await;
                break why;
            }
        }
    };
    finish(&state, &r, reason).await;
}

/// Runs a Files session (the SSH connection, for SFTP) until it ends.
async fn run_files(state: State, r: Arc<Running>) {
    let ssh = r.ssh.clone().expect("a Files session has SSH");
    let mut stop = r.stop.subscribe();
    let reason = tokio::select! {
        why = ssh.closed() => why,
        _ = stop.changed() => stop.borrow().clone().unwrap_or_else(|| "ended".into()),
    };
    finish(&state, &r, reason).await;
}

async fn finish(state: &State, r: &Arc<Running>, reason: String) {
    state.live.remove(r.id);
    r.ended.send_replace(Some(reason.clone()));
    if let Some(ssh) = &r.ssh {
        let _ = tokio::time::timeout(END_GRACE, ssh.close()).await;
    }
    let _ = log(
        state,
        &r.user,
        r.host,
        r.level,
        "ended",
        r.place(),
        Some(reason),
    )
    .await;
    tracing::info!("server session ended");
}

/// The first hop of a target: the one the server connects to itself.
fn first_hop(t: &Target) -> &Target {
    let mut cur = t;
    while let Some(j) = &cur.jump {
        cur = j;
    }
    cur
}

fn hops(t: &Target) -> usize {
    let mut n = 1;
    let mut cur = t;
    while let Some(j) = &cur.jump {
        n += 1;
        cur = j;
    }
    n
}

impl From<Failure> for StartResponse {
    fn from(f: Failure) -> StartResponse {
        match f {
            Failure::HostKeyUnknown {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
            } => StartResponse::HostKeyUnknown {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
            },
            Failure::HostKeyChanged {
                host,
                port,
                expected,
                got,
            } => StartResponse::HostKeyChanged {
                host,
                port,
                expected,
                got,
            },
            Failure::SignIn(message) | Failure::Failed(message) => {
                StartResponse::Failed { message }
            }
        }
    }
}

fn failure_note(f: &Failure) -> String {
    match f {
        Failure::HostKeyUnknown { .. } => "host key not trusted yet".into(),
        Failure::HostKeyChanged { .. } => "host key changed".into(),
        Failure::SignIn(m) | Failure::Failed(m) => m.clone(),
    }
}

/// Whether the account may connect to `target` from the server, and where
/// its first connection goes: server sessions allowed (at `level`, or at
/// all for a host of a workspace the server was handed), the hop
/// count, Telnet, and the relay's port and address rules. A refusal is
/// logged. Shared by sessions and the level 2 work (tunnels, monitoring,
/// scheduled snippets).
pub(crate) async fn route(
    state: &State,
    uid: &str,
    host: Uuid,
    level: Option<Level>,
    target: &Target,
) -> Result<Vec<std::net::SocketAddr>, AppError> {
    let logged = level.unwrap_or(Level::PerSession);
    let refuse = |why: String| {
        let place = super::place(target);
        async move {
            let _ = log(state, uid, host, logged, "refused", place, Some(why)).await;
        }
    };
    let allowed = match level {
        Some(l) => permitted(state, uid, l).await?,
        None => permitted_any(state, uid).await?,
    };
    if !allowed {
        refuse("not allowed".into()).await;
        return Err(AppError::Api(
            ErrorCode::ServerSessionsOff,
            "server sessions are not on for your account on this server",
        ));
    }
    if hops(target) > MAX_HOPS {
        return Err(AppError::bad_request("too many jump hosts"));
    }
    let relay = state.relay.clone();
    if target.protocol == Protocol::Telnet && !relay.config.telnet {
        let why = "the server's admin does not allow Telnet".to_string();
        refuse(why.clone()).await;
        return Err(AppError::Told(ErrorCode::RelayRefused, why));
    }
    let first = first_hop(target);
    if !relay.config.port_allowed(first.port) {
        let why = format!(
            "the server's admin does not allow connections to port {}",
            first.port
        );
        refuse(why.clone()).await;
        return Err(AppError::Told(ErrorCode::RelayRefused, why));
    }
    let name = relay::clean_host(&first.address)
        .ok_or(AppError::bad_request("that is not a host name or address"))?
        .to_string();
    match relay::resolve(&relay, &name, first.port).await {
        Ok(a) => Ok(a),
        Err(e) => {
            let why = match &e {
                AppError::Told(_, m) => m.clone(),
                _ => "refused".into(),
            };
            refuse(why).await;
            Err(e)
        }
    }
}

/// `POST /v1/server-sessions/start`.
pub async fn start(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<StartRequest>,
) -> Result<Json<StartResponse>, AppError> {
    let by_host = req.host.is_some();
    let (host, level, target) = match (req.host, req.handoff, req.stored) {
        (Some(host), None, None) => {
            // The device's port forwards can't move to the server; a Files
            // tab has none.
            let use_ = match req.no_forwards || req.kind == Kind::Files {
                true => TargetUse::Unattended,
                false => TargetUse::Session,
            };
            let target = hub::open::target(&state, &user.uid, host, use_).await?;
            (host, Level::PerSession, target)
        }
        (None, Some(id), None) => {
            let Handoff {
                host,
                level,
                target,
                ..
            } = state.handoffs.withdraw(&user.uid, id).ok_or(AppError::Api(
                ErrorCode::NotFound,
                "that handoff is unknown, used or expired: hand the host over again",
            ))?;
            (host, level, target)
        }
        (None, None, Some(host)) => {
            let target = super::stored::open(&state, &user.uid, host).await?;
            (host, Level::Stored, target)
        }
        _ => {
            return Err(AppError::bad_request(
                "start with a host, a handoff or a kept credential",
            ));
        }
    };
    if req.kind == Kind::Files && target.protocol != Protocol::Ssh {
        return Err(AppError::bad_request("Files need an SSH host (SFTP)"));
    }
    if let Some(c) = &req.command
        && (target.protocol != Protocol::Ssh
            || req.kind != Kind::Terminal
            || c.len() > MAX_COMMAND
            || c.contains('\0'))
    {
        return Err(AppError::bad_request(
            "a command is only for SSH terminals, and at most 4096 bytes",
        ));
    }
    // An approval rule may hold opening this host (#110).
    let kind = match req.kind {
        Kind::Files => opnterm_proto::approvals::ActionKind::Files,
        _ => opnterm_proto::approvals::ActionKind::Terminal,
    };
    // Checked now, used up only once the session opened, so a failed
    // start keeps the approval.
    let (uid, approval) = (user.uid.clone(), req.approval);
    state
        .db
        .call(move |c| crate::approvals::check(c, &uid, host, kind, approval).map(|_| ()))
        .await?;
    let addrs = route(
        &state,
        &user.uid,
        host,
        (!by_host).then_some(level),
        &target,
    )
    .await?;
    let reserved = state
        .live
        .reserve(&user.uid)
        .map_err(|why| AppError::Api(ErrorCode::ServerSessionsBusy, why))?;
    let (address, port, protocol) = (target.address.clone(), target.port, target.protocol);
    let size = req.size.unwrap_or(DEFAULT_SIZE).clamped();
    // Only tmux terminals start with a command.
    let tmux = req.command.is_some();
    // The target (and its credential) is moved in and dropped once signed in.
    let opened = tokio::time::timeout(
        OPEN_TIMEOUT,
        connect::open(target, &addrs, req.kind, size, req.command),
    )
    .await
    .unwrap_or_else(|_| Err(Failure::Failed("connecting took too long".into())));
    let opened = match opened {
        Ok(o) => o,
        Err(f) => {
            let _ = log(
                &state,
                &user.uid,
                host,
                level,
                "failed",
                Some((address, port)),
                Some(failure_note(&f)),
            )
            .await;
            return Ok(Json(f.into()));
        }
    };
    let uid = user.uid.clone();
    let used = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            crate::approvals::consume(&tx, &uid, host, kind, approval)?;
            tx.commit()?;
            Ok(())
        })
        .await;
    // If another start used it meanwhile, the opened session is dropped.
    used?;
    let (stop, _) = watch::channel(None);
    let (ended, _) = watch::channel(None);
    let now = now();
    let (terminal, events) = match opened.session {
        Some(h) => {
            let screen = Screen::new(size, state.live.config.scrollback);
            let (output, _) = broadcast::channel(OUTPUT_BACKLOG);
            (
                Some(Terminal {
                    screen: Mutex::new(screen),
                    output,
                    input: h.input,
                }),
                Some(h.events),
            )
        }
        None => (None, None),
    };
    let r = Arc::new(Running {
        id: Uuid::new_v4(),
        user: user.uid.clone(),
        host,
        level,
        by_host,
        kind: req.kind,
        protocol,
        address,
        port,
        started: now,
        tmux,
        active: AtomicI64::new(now),
        viewers: AtomicU32::new(0),
        terminal,
        ssh: opened.ssh,
        _hops: opened.hops,
        stop,
        ended,
    });
    state.live.insert(r.clone());
    drop(reserved);
    let _ = log(
        &state,
        &user.uid,
        host,
        level,
        "started",
        r.place(),
        Some(
            match r.kind {
                Kind::Terminal => "terminal",
                Kind::Files => "files",
            }
            .into(),
        ),
    )
    .await;
    tracing::info!("server session started");
    match events {
        Some(ev) => tokio::spawn(run_terminal(state.clone(), r.clone(), ev)),
        None => tokio::spawn(run_files(state.clone(), r.clone())),
    };
    Ok(Json(StartResponse::Started { session: r.info() }))
}

/// `GET /v1/server-sessions/running`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Json<RunningList> {
    let limits = state.live.limits();
    Json(RunningList {
        sessions: state.live.of(&user.uid).iter().map(|r| r.info()).collect(),
        max_per_user: limits.max_per_user,
        idle_secs: u64::from(limits.idle_hours) * 3600,
        idle_tmux_secs: u64::from(limits.idle_tmux_hours) * 3600,
    })
}

/// `DELETE /v1/server-sessions/running/{id}`.
pub async fn end(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    let r = state
        .live
        .get(&user.uid, id)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    r.end("ended from a device");
    Ok(Json(Empty {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(user: &str, kind: Kind, active: i64, viewers: u32) -> Arc<Running> {
        let (stop, _) = watch::channel(None);
        let (ended, _) = watch::channel(None);
        Arc::new(Running {
            id: Uuid::new_v4(),
            user: user.into(),
            host: Uuid::new_v4(),
            level: Level::PerSession,
            by_host: false,
            kind,
            protocol: Protocol::Ssh,
            address: "h".into(),
            port: 22,
            started: 0,
            tmux: user == "tmux",
            active: AtomicI64::new(active),
            viewers: AtomicU32::new(viewers),
            terminal: None,
            ssh: None,
            _hops: vec![],
            stop,
            ended,
        })
    }

    fn cfg(per_user: usize, total: usize) -> SessionsConfig {
        SessionsConfig {
            max_per_user: per_user,
            max_total: total,
            idle_secs: 3600,
            idle_tmux_secs: 2 * 3600,
            scrollback: 10,
            ..SessionsConfig::default()
        }
    }

    #[test]
    fn limits_count_running_and_starting_sessions() {
        let live = Live::new(cfg(2, 3));
        let a = live.reserve("a").unwrap();
        live.insert(running("a", Kind::Terminal, 0, 0));
        assert!(live.reserve("a").is_err(), "a has 2 (one starting)");
        drop(a);
        let _a2 = live.reserve("a").unwrap();
        let _b = live.reserve("b").unwrap();
        assert!(live.reserve("c").is_err(), "the server has 3");
    }

    #[test]
    fn idle_terminals_and_unused_files_end() {
        let live = Live::new(cfg(9, 9));
        let idle = running("a", Kind::Terminal, 0, 0);
        let watched = running("a", Kind::Terminal, 0, 1);
        let recent = running("a", Kind::Terminal, 3000, 0);
        let files = running("a", Kind::Files, 3500, 0);
        let tmux = running("tmux", Kind::Terminal, 0, 0);
        for r in [&idle, &watched, &recent, &files, &tmux] {
            live.insert(r.clone());
        }
        live.sweep_idle(3600);
        assert_eq!(
            idle.stop.borrow().as_deref(),
            Some("nobody attached for 1 hour")
        );
        assert!(watched.stop.borrow().is_none());
        assert!(recent.stop.borrow().is_none());
        assert_eq!(files.stop.borrow().as_deref(), Some("the Files tab closed"));
        // A terminal running tmux has its own, longer time (#116).
        assert!(tmux.stop.borrow().is_none());
        live.sweep_idle(2 * 3600);
        assert_eq!(
            tmux.stop.borrow().as_deref(),
            Some("nobody attached for 2 hours")
        );
    }

    #[test]
    fn viewers_are_capped_and_counted_out() {
        let r = running("a", Kind::Terminal, 0, 0);
        let vs: Vec<_> = (0..MAX_VIEWERS).map(|_| r.viewer().unwrap()).collect();
        assert!(r.viewer().is_none());
        assert!(!r.has_room());
        drop(vs);
        assert_eq!(r.info().viewers, 0);
        // The first reason to end wins.
        r.end("one");
        r.end("two");
        assert_eq!(r.stop.borrow().as_deref(), Some("one"));
    }

    #[test]
    fn ending_by_account_and_level() {
        let live = Live::new(cfg(9, 9));
        let a = running("a", Kind::Terminal, 0, 0);
        let b = running("b", Kind::Terminal, 0, 0);
        live.insert(a.clone());
        live.insert(b.clone());
        live.end_user("a", "gone");
        assert!(a.stop.borrow().is_some() && b.stop.borrow().is_none());
        live.end_level(Level::PerSession, "off");
        assert_eq!(b.stop.borrow().as_deref(), Some("off"));
        assert_eq!(live.of("a").len(), 1);
        assert!(live.get("b", a.id).is_none(), "only the owner sees it");
    }
}
