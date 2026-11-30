// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm self-hosted server: accounts, sign-in and sessions.

mod api;
pub mod config;
mod crypto;
mod db;
mod error;
mod pages;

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
    });
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = api::router(state.clone());
    println!("listening on {addr}");
    tracing::info!("opnterm-server {} ready", env!("CARGO_PKG_VERSION"));
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| e.to_string())?;
    state.db.checkpoint();
    tracing::info!("stopped");
    Ok(())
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

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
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
