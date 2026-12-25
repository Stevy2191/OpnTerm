// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm self-hosted server: accounts, sign-in, sessions and encrypted item sync.

pub mod admin_cli;
mod api;
mod approvals;
mod backup;
pub mod capture;
pub mod config;
mod crypto;
mod db;
mod discovery;
mod error;
mod hub;
mod limit;
mod notify;
mod pages;
mod relay;
pub mod release;
mod rolled_back;
mod sessions;
mod shared;
mod totp;
mod web;
mod webauthn;

pub use config::Config;

use crypto::{AuthHasher, ServerKeys};
use db::Db;
use std::sync::Arc;
use tokio::net::TcpListener;

pub(crate) struct AppState {
    /// When the server started (Unix seconds), for its uptime.
    pub started: i64,
    pub db: Db,
    pub keys: ServerKeys,
    pub hasher: AuthHasher,
    pub public_url: String,
    pub trusted_proxies: Vec<config::Cidr>,
    pub sync_quota: config::SyncQuota,
    pub backups: Arc<backup::Backups>,
    /// The browser client's folder, when it holds an `index.html`.
    pub web_dir: Option<std::path::PathBuf>,
    /// The web client's connection relay.
    pub relay: Arc<relay::Relay>,
    /// The sessions key pair (`OPNTERM_SESSIONS_KEY`).
    pub sessions_key: sessions::SessionsKey,
    /// The workspace keys the server opened, in memory only (#131).
    pub hub_keys: hub::keys::HubKeys,
    /// The workspaces it read with them, in memory only.
    pub hub_opened: hub::open::Opened,
    /// Held while what is shared with someone is brought up to date.
    pub guests: tokio::sync::Mutex<()>,
    /// Sessions running on the server.
    pub live: sessions::live::Live,
    /// Tickets to attach to them.
    pub tickets: sessions::attach::Tickets,
    /// The sessions key before a change (`OPNTERM_SESSIONS_KEY_PREVIOUS`):
    /// what is kept sealed to it is sealed again at start.
    pub sessions_key_previous: Option<sessions::SessionsKey>,
    /// Tunnels the server runs.
    pub tunnels: sessions::tunnels::Tunnels,
    /// Monitoring of the workspaces' hosts.
    pub monitor: sessions::monitor::Monitor,
    /// Scheduled snippets running now.
    pub runs: sessions::schedules::Runs,
    /// The opt-in update check's last answer.
    pub updates: api::update::Updates,
    /// Network discovery: scans, and the passive listeners' state.
    pub discovery: discovery::Discovery,
    /// Wakes the notification pusher (#111).
    pub pusher: tokio::sync::Notify,
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Open the database, handle the first-admin setup token, and serve on
/// `listener` until SIGTERM / Ctrl-C. Prints `listening on <addr>` once ready.
pub async fn serve(config: Config, listener: TcpListener) -> Result<(), String> {
    let conn = db::open(&config.data_dir, &config.db_path())
        .map_err(|e| format!("cannot open database {}: {e}", config.db_path().display()))?;
    if let Some(token) = ensure_setup_token(&conn).map_err(|e| format!("database error: {e}"))? {
        // Apps that predate the server's web page take the older link. The
        // web link comes last: install.sh shows the last `setup link:` line.
        // Its token is after `#`, which browsers never send, so it stays
        // out of the server's and any proxy's logs.
        println!(
            "for the OpnTerm app instead: {}/setup/{token}",
            config.public_url
        );
        println!("setup link: {}/#setup={token}", config.public_url);
    }
    backup::clean_leftovers(&config.data_dir);
    relay::close_leftovers(&conn).map_err(|e| format!("database error: {e}"))?;
    let db = Db::new(conn);
    let keys = ServerKeys::derive(&config.secret_key);
    // Tells open relay connections that the server is stopping (graceful
    // shutdown waits for every connection, and a WebSocket never ends by
    // itself).
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let backups = Arc::new(backup::Backups::new(
        db.clone(),
        keys.backup_seal.clone(),
        config.secret_key.clone(),
        config.data_dir.clone(),
        config.db_path(),
        config.backup_dir.clone(),
        config.test_sftp_key.clone(),
    ));
    let state = Arc::new(AppState {
        started: now(),
        db,
        keys,
        hasher: tokio::task::spawn_blocking(AuthHasher::new)
            .await
            .map_err(|e| e.to_string())?,
        public_url: config.public_url.clone(),
        trusted_proxies: config.trusted_proxies.clone(),
        sync_quota: config.sync_quota,
        backups: backups.clone(),
        web_dir: web::bundle_dir(&config.web_dir),
        relay: Arc::new(relay::Relay::new(config.relay.clone(), stop_rx)),
        sessions_key: sessions::SessionsKey::new(config.sessions_key.clone()),
        hub_keys: hub::keys::HubKeys::default(),
        hub_opened: hub::open::Opened::default(),
        guests: tokio::sync::Mutex::new(()),
        live: sessions::live::Live::new(config.sessions.clone()),
        tickets: sessions::attach::Tickets::default(),
        sessions_key_previous: config
            .sessions_key_previous
            .clone()
            .map(sessions::SessionsKey::new),
        tunnels: sessions::tunnels::Tunnels::new(config.sessions.clone()),
        monitor: sessions::monitor::Monitor::default(),
        runs: sessions::schedules::Runs::default(),
        updates: api::update::Updates::new(config.test_releases_url.clone(), &config.data_dir)
            .with_test_release_files(config.test_release_files.clone()),
        discovery: discovery::Discovery::new(config.discovery.clone()),
        pusher: tokio::sync::Notify::new(),
    });
    // Session limits an admin saved win over the environment's (#116).
    match state.db.call(|c| api::admin::saved_limits(c)).await {
        Ok(Some(l)) => state.live.set_limits(l),
        Ok(None) => {}
        Err(e) => tracing::warn!("could not read the saved session limits: {e}"),
    }
    backups.spawn_scheduler();
    sessions::spawn_sweeper(state.clone());
    match hub::keys::rotate(&state).await {
        Ok(0) => {}
        Ok(n) => println!("sealed {n} kept item(s) again to the new sessions key"),
        Err(e) => {
            return Err(format!(
                "could not seal kept items to the new sessions key: {e}"
            ));
        }
    }
    hub::link::all(&state).await;
    sessions::tunnels::start_all(&state).await;
    sessions::monitor::spawn(state.clone());
    sessions::schedules::spawn(state.clone());
    api::history::spawn(state.clone());
    notify::spawn(state.clone());
    approvals::spawn(state.clone());
    discovery::spawn(state.clone());
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = api::router(state.clone());
    let signal = shutdown_signal();
    let shutdown = async move {
        signal.await;
        let _ = stop_tx.send(true);
    };
    println!("listening on {addr}");
    tracing::info!("opnterm-server {} ready", env!("CARGO_PKG_VERSION"));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|e| e.to_string())?;
    state.live.end_all("the server stopped").await;
    state.db.checkpoint();
    tracing::info!("stopped");
    Ok(())
}

/// `opnterm-server restore [--check] [--force] <file>` (server stopped).
/// `OPNTERM_DATA` is the data directory; `key` is the backup key as shown.
/// Returns the lines to print.
pub fn restore(args: &[String], key: &str) -> Result<Vec<String>, String> {
    let mut check = false;
    let mut force = false;
    let mut file = None;
    for a in args {
        match a.as_str() {
            "--check" => check = true,
            "--force" => force = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if file.is_none() => file = Some(std::path::PathBuf::from(s)),
            _ => return Err("give one backup file".into()),
        }
    }
    let file = file.ok_or(RESTORE_USAGE)?;
    let key = backup::format::BackupKey::parse(key)
        .ok_or("that is not a backup key (13 groups of 4 letters and digits)")?;
    let data_dir = std::env::var("OPNTERM_DATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| config::DEFAULT_DATA.into());
    let current_secret = std::env::var("OPNTERM_SECRET_KEY")
        .ok()
        .and_then(|s| config::parse_secret(Some(&s)).ok())
        .map(|z| z.to_vec());
    backup::restore::run(
        &backup::restore::Options {
            file,
            data_dir: data_dir.into(),
            check,
            force,
            current_secret,
        },
        &key,
    )
}

pub const RESTORE_USAGE: &str = "usage: opnterm-server restore [--check] [--force] <backup file>
  --check  only verify the backup (needs the backup key; changes nothing)
  --force  replace an existing database (it is kept next to the new one)
Stop the server first. The backup key is read from OPNTERM_BACKUP_KEY or asked for.";

/// `opnterm-server --healthcheck`: GET `/healthz` on `127.0.0.1:<port>` and
/// succeed only on a 200 answer. Used by the container HEALTHCHECK, so the
/// image needs no curl or wget. Needs no configuration besides the port.
pub fn healthcheck(port: u16) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};
    use std::time::Duration;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let timeout = Duration::from_secs(3);
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("{addr}: {e}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .map_err(|e| format!("{addr}: {e}"))?;
    // The status line fits easily in the first 64 bytes.
    let mut buf = [0u8; 64];
    let mut n = 0;
    while n < buf.len() {
        match stream.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) => return Err(format!("{addr}: {e}")),
        }
        if buf[..n].contains(&b'\n') {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let status_line = head.lines().next().unwrap_or("");
    match status_line.split_whitespace().nth(1) {
        Some("200") => Ok(()),
        _ => Err(format!("unhealthy: {status_line:?}")),
    }
}

/// With no users: replace any setup token with a new one and return it.
/// With users: delete any leftover setup token.
fn ensure_setup_token(conn: &rusqlite::Connection) -> Result<Option<String>, error::AppError> {
    if db::user_count(conn)? > 0 {
        conn.execute("DELETE FROM setup", [])?;
        return Ok(None);
    }
    let token = crypto::new_token();
    let hash = crypto::hash_token(&token);
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM setup", [])?;
    tx.execute("INSERT INTO setup (token_hash) VALUES (?1)", [&hash[..]])?;
    tx.commit()?;
    Ok(Some(token))
}

/// Resolves on SIGTERM or Ctrl-C. The SIGTERM handler is installed when this
/// is called (not when first polled), so a signal sent right after the
/// `listening on` line is never missed.
fn shutdown_signal() -> impl std::future::Future<Output = ()> {
    #[cfg(unix)]
    let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    async move {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let term = async move {
            match term {
                Some(mut s) => {
                    s.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        #[cfg(not(unix))]
        let term = std::future::pending::<()>();
        tokio::select! {
            _ = ctrl_c => {},
            _ = term => {},
        }
        tracing::info!("shutting down");
    }
}
