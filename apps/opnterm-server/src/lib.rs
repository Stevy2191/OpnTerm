// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm self-hosted server: accounts, sign-in, sessions and encrypted item sync.

mod api;
pub mod config;
mod crypto;
mod db;
mod error;
mod limit;
mod pages;
mod totp;

pub use config::Config;

use crypto::{AuthHasher, ServerKeys};
use db::Db;
use std::sync::Arc;
use tokio::net::TcpListener;

pub(crate) struct AppState {
    pub db: Db,
    pub keys: ServerKeys,
    pub hasher: AuthHasher,
    pub public_url: String,
    pub trusted_proxies: Vec<config::Cidr>,
    pub sync_quota: config::SyncQuota,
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
        println!("setup link: {}/setup/{token}", config.public_url);
    }
    let state = Arc::new(AppState {
        db: Db::new(conn),
        keys: ServerKeys::derive(&config.secret_key),
        hasher: tokio::task::spawn_blocking(AuthHasher::new)
            .await
            .map_err(|e| e.to_string())?,
        public_url: config.public_url.clone(),
        trusted_proxies: config.trusted_proxies.clone(),
        sync_quota: config.sync_quota,
    });
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = api::router(state.clone());
    let shutdown = shutdown_signal();
    println!("listening on {addr}");
    tracing::info!("opnterm-server {} ready", env!("CARGO_PKG_VERSION"));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|e| e.to_string())?;
    state.db.checkpoint();
    tracing::info!("stopped");
    Ok(())
}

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
